// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillRectilinear::fill_surface_by_lines,
//! Fill::_adjust_solid_spacing and Flow::with_spacing. See parent for attribution.
use super::{BridgeDirection, BridgeLines, BridgePath, BridgePaths, Surfaces, supported};
use crate::{
    Regions, Segment,
    bead::Line,
    connect::{BridgeGrid, bridge_turns},
    geometry,
};
use pipeline::{Artifact, Result, Stage};

#[derive(Hash)]
pub(super) struct SpanLines(pub Line);

#[derive(Hash)]
struct Pass {
    direction: BridgeDirection,
    reverse_sweep: bool,
    area: BridgeGrid,
    clips: Vec<Segment>,
    nominal: Line,
    line: Line,
    fitted_width_nm: i64,
}

impl Pass {
    // LayerRegion::simplify_path. Reduce a connected air path only after
    // every original turn passed the contact test. Keep both free ends
    // and reject a shortcut across a void or an unsupported new endpoint.
    fn simplify(
        &self,
        points: &mut crate::Ring,
        tolerance: u32,
        landing: impl Fn(crate::Point) -> bool,
    ) -> Result<()> {
        if tolerance == 0 || points.len() <= 2 {
            return Ok(());
        }
        let reduced = geometry::douglas_peucker(points, f64::from(tolerance), false);
        if reduced.len() < points.len()
            && reduced.len() >= 2
            && reduced.first() == points.first()
            && reduced.last() == points.last()
            && reduced.array_windows().all(|[a, b]| a != b)
            && reduced.iter().copied().all(landing)
            && self.covers(&reduced)?
        {
            *points = reduced;
        }
        Ok(())
    }

    fn covers(&self, path: &[crate::Point]) -> Result<bool> {
        match &self.area {
            BridgeGrid::Object(area) => geometry::covers_path(area, path),
            BridgeGrid::Working(grid) => {
                let path: Vec<_> = path
                    .iter()
                    .map(|p| p.map(|x| x * geometry::FinePolygons::UNITS_PER_UM))
                    .collect();
                geometry::covers_path(grid.working_rings(), &path)
            }
        }
    }
}

#[derive(Hash, Default)]
pub struct BridgeDraft {
    passes: Vec<Pass>,
}

impl BridgeDraft {
    pub fn fine_islands(&self) -> usize {
        self.passes
            .iter()
            .filter(|pass| matches!(pass.area, BridgeGrid::Working(_)))
            .count()
    }
    pub fn lines(&self) -> usize {
        self.passes.iter().map(|p| p.clips.len()).sum()
    }
    pub fn islands(&self) -> usize {
        self.passes.len()
    }

    /// One directed angle per island, before the route planner may
    /// reverse an entire connected chain.
    pub fn sweep_degrees(&self) -> impl Iterator<Item = f64> + '_ {
        self.passes
            .iter()
            .map(|p| f64::from(p.direction.0) / 1000. + if p.reverse_sweep { 180. } else { 0. })
    }

    pub(super) fn connect(
        &self,
        banks: &Regions,
        tolerance: u32,
        landing: impl Fn(crate::Point, i64) -> bool,
    ) -> Result<BridgePaths> {
        let mut lines = BridgeLines::default();
        let mut fits = Vec::new();
        let mut out = BridgePaths::default();
        for pass in &self.passes {
            let frame = pass.direction.frame().reversed(pass.reverse_sweep);
            let width_um = pass.line.width_um;
            let connected = bridge_turns(
                &pass.clips,
                &pass.area,
                pass.nominal,
                pass.line,
                &|point| landing(frame.restore(point), width_um),
                &mut out.split_turns,
            )?;
            if !out.directions.contains(&pass.direction) {
                out.directions.push(pass.direction);
            }
            for mut points in connected.chains {
                pass.simplify(&mut points, tolerance, |p| {
                    landing(frame.restore(p), width_um)
                })?;
                for p in &mut points {
                    *p = frame.restore(*p);
                }
                points.dedup();
                if points.len() < 2 {
                    continue;
                }
                if !supported(points[0], banks) || !supported(*points.last().unwrap(), banks) {
                    out.without_two_landings += 1;
                }
                fits.push(super::BridgeFit {
                    width_nm: pass.fitted_width_nm,
                    nominal: pass.nominal,
                    segments: points.len() - 1,
                });
                lines.paths.push(BridgePath { points, width_um });
            }
        }
        out.lines = Artifact::new(lines);
        out.fits = Artifact::new(fits);
        Ok(out)
    }
}

// The expansion scan reads coarse material masks only. Restore native
// contours here, clipping away any bank awarded to a higher-priority
// internal span before fitting the first row.
#[derive(Hash)]
pub(super) struct AirLines(pub Line);

type AirGroups = (Artifact<Surfaces>, Artifact<Surfaces>);

fn bearing(face: &super::BridgeSurface) -> (bool, BridgeDirection) {
    (face.reverse_sweep, face.direction)
}

// Studio v02.09.02.62, Fill.cpp:460–471. Later groups lose a 0.1 µm
// margin to all earlier groups. Use each original contour once, before
// any margin or rotation. Equal bearings belong to the same fill group.
// Only row masks change. Support and material still use the awarded area.
fn air_margins(groups: &mut [super::BridgeSurface]) -> Result<()> {
    if groups.len() < 2 || groups.iter().any(|g| g.detail.is_none()) {
        return Ok(());
    }
    groups.sort_by_key(|s| std::cmp::Reverse(bearing(s)));
    let mut previous: Vec<Artifact<geometry::FineRegions>> = Vec::new();
    for group in groups.chunk_by_mut(|a, b| bearing(a) == bearing(b)) {
        let margin = (!previous.is_empty())
            .then(|| {
                geometry::FinePolygons::from_grids(previous.iter().map(|p| &**p)).group_margin()
            })
            .transpose()?;
        for face in group {
            if let Some(detail) = &mut face.detail {
                previous.push(detail.clone());
                if let Some(margin) = &margin {
                    *detail = Artifact::new(detail.polygons().difference(margin)?.grid());
                }
            }
        }
    }
    Ok(())
}

fn air_groups(detected: &Surfaces, assigned: &Surfaces) -> Result<Surfaces> {
    let mut groups = assigned.clone();
    let merged = detected.len() != assigned.len();
    for (i, dst) in groups.iter_mut().enumerate() {
        if dst.area.is_empty() {
            continue;
        }
        let (source, detail) = if merged {
            // A forced angle combines all detected islands.
            let faces = detected
                .iter()
                .filter_map(|s| s.detail.as_deref().cloned())
                .collect::<Vec<_>>();
            if faces.len() != detected.len() {
                continue;
            }
            (
                Artifact::new(super::footprint(detected)?),
                Artifact::new(geometry::FineRegions::combine(faces)),
            )
        } else {
            let src = &detected[i];
            let Some(detail) = &src.detail else { continue };
            (src.area.clone(), detail.clone())
        };
        dst.detail = if source.fingerprint() == dst.area.fingerprint() {
            Some(detail)
        } else {
            let cut = geometry::difference(&source, &dst.area)?;
            let cut = geometry::FinePolygons::new(&cut).group_margin()?;
            Some(Artifact::new(detail.polygons().difference(&cut)?.grid()))
        };
    }
    groups.retain(|s| !s.area.is_empty());
    air_margins(&mut groups)?;
    Ok(groups)
}

impl Stage for AirLines {
    type Input = (Artifact<AirGroups>, Artifact<Regions>);
    type Output = BridgeDraft;
    const NAME: &'static str = SpanLines::NAME;
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        format!(
            "{} · 0.1 µm between air groups",
            SpanLines(self.0).settings()
        )
    }
    fn run(&self, (groups, footprint): &Self::Input) -> Result<BridgeDraft> {
        let faces = air_groups(&groups.0, &groups.1)?;
        SpanLines(self.0).run(&(Artifact::new(faces), footprint.clone()))
    }
    fn bytes(o: &BridgeDraft) -> usize {
        SpanLines::bytes(o)
    }
}

impl Stage for SpanLines {
    type Input = (Artifact<Surfaces>, Artifact<Regions>);
    type Output = BridgeDraft;
    const NAME: &'static str = "Bridge rows";
    const VERSION: u32 = 8;
    fn settings(&self) -> String {
        format!("Per island · {} · up to 120% spacing", self.0)
    }
    fn run(&self, (surfaces, footprint): &Self::Input) -> Result<BridgeDraft> {
        let mut out = BridgeDraft::default();
        if footprint.is_empty() {
            return Ok(out);
        }
        self.0.validate()?;
        // Studio Fill.cpp 460–471 applies union_safety_offset_ex to
        // the first fill group when it contains multiple islands. Keep
        // its 0.1 µm margin through rotation, row fitting and the two
        // turn offsets. Dropping it can change which inner crossings
        // touch a row even when the rounded endpoints are identical.
        // SurfaceFillParams::operator< orders groups by decreasing full
        // bearing. Keep that order through row generation, including for
        // coincident endpoints at the later chaining stage. Equal keys
        // preserve the source order within a group.
        let mut ordered: Vec<_> = surfaces.iter().collect();
        ordered.sort_by_key(|s| std::cmp::Reverse(bearing(s)));
        let first = ordered.first().map(|s| bearing(s));
        for surface in ordered {
            let frame = surface.direction.frame().reversed(surface.reverse_sweep);
            let islands: Vec<_> = if let Some(detail) = &surface.detail {
                detail
                    .scan()?
                    .grid()
                    .components()
                    .map(BridgeGrid::Working)
                    .collect()
            } else {
                geometry::components(&surface.area)
                    .into_iter()
                    .map(BridgeGrid::Object)
                    .collect()
            };
            let padded = Some(bearing(surface)) == first && islands.len() > 1;
            for island in islands {
                let area = match island {
                    BridgeGrid::Object(area) if !padded => {
                        BridgeGrid::Object(frame.project_area(&area))
                    }
                    other => {
                        let source = match other {
                            BridgeGrid::Object(area) => geometry::FinePolygons::new(&area),
                            BridgeGrid::Working(detail) => detail.polygons(),
                        };
                        let source = if padded { source.safety()? } else { source };
                        BridgeGrid::Working(source.project_bridge(|p| frame.project(p))?)
                    }
                };
                let (rings, line, step_nm, pattern) = match &area {
                    BridgeGrid::Object(area) => {
                        let ys = area[0].iter().map(|p| p[1]);
                        let span = ys.clone().max().unwrap() - ys.min().unwrap();
                        let (line, step_nm) = self.0.fit(span);
                        (
                            area.as_slice(),
                            line,
                            step_nm,
                            geometry::Pattern::Fitted { step_nm },
                        )
                    }
                    BridgeGrid::Working(area) => {
                        let rings = area.working_rings();
                        if rings.is_empty() {
                            continue;
                        }
                        let ys = rings.iter().flatten().map(|p| p[1]);
                        let span = ys.clone().max().unwrap() - ys.min().unwrap();
                        let (line, step_nm) = self.0.fit_working(span);
                        let step = step_nm / (1000 / geometry::FinePolygons::UNITS_PER_UM);
                        (rings, line, step_nm, geometry::Pattern::FittedGrid { step })
                    }
                };
                let clips = geometry::lines(rings, false, line, pattern)?;
                if clips.is_empty() {
                    continue;
                }
                out.passes.push(Pass {
                    direction: surface.direction,
                    reverse_sweep: surface.reverse_sweep,
                    area,
                    clips,
                    nominal: self.0,
                    line,
                    fitted_width_nm: step_nm + (self.0.width_um - self.0.pitch_um) * 1000,
                });
            }
        }
        Ok(out)
    }
    fn bytes(o: &BridgeDraft) -> usize {
        o.passes.capacity() * size_of::<Pass>()
            + o.passes
                .iter()
                .map(|p| {
                    let bytes = match &p.area {
                        BridgeGrid::Object(area) => crate::stages::Normalize::bytes(area),
                        BridgeGrid::Working(area) => area.bytes(),
                    };
                    bytes + p.clips.capacity() * size_of::<Segment>()
                })
                .sum::<usize>()
    }
}

#[derive(Hash)]
pub(super) struct Air;
impl Stage for Air {
    type Input = (
        Artifact<BridgeDraft>,
        Option<(
            Artifact<Regions>,
            Artifact<pipeline::Window<crate::WallPaths>>,
            u32,
        )>,
    );
    type Output = BridgePaths;
    const NAME: &'static str = "Air bridge turns";
    const VERSION: u32 = 7;
    fn settings(&self) -> String {
        "Supported turns · path simplification".into()
    }
    fn run(&self, (draft, support): &Self::Input) -> Result<BridgePaths> {
        let Some((banks, walls, resolution)) = support else {
            return Ok(BridgePaths::default());
        };
        draft.connect(banks, *resolution, |p, width| {
            supported(p, banks)
                || [-1, 0].into_iter().any(|offset| {
                    walls
                        .at(offset)
                        .is_some_and(|paths| super::anchoring::meets_wall(paths, p, width))
                })
        })
    }
    fn bytes(out: &BridgePaths) -> usize {
        out.bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BridgeSurface;

    #[test]
    fn earlier_air_groups_clip_row_masks_once_before_spacing() {
        let face = |l, r, angle, reverse_sweep| {
            let fine = geometry::FineRegions::from_normalized_ticks(vec![vec![
                [l, 0],
                [r, 0],
                [r, 800000],
                [l, 800000],
            ]]);
            BridgeSurface {
                area: Artifact::new(fine.polygons().into_regions().unwrap()),
                detail: Some(Artifact::new(fine)),
                direction: BridgeDirection(angle),
                reverse_sweep,
            }
        };
        let first = face(-300000, 0, 178000, true);
        let next = face(0, 226205, 90000, true);
        let peer = face(226205, 526205, 90000, true);
        let last = face(526205, 826205, 90000, false);
        let faces = vec![last, next, first, peer];
        let outline = super::super::footprint(&faces).unwrap();
        let awarded = air_groups(&faces, &faces).unwrap();
        let left = |face: &BridgeSurface| {
            face.detail.as_ref().unwrap().working_rings()[0]
                .iter()
                .map(|p| p[0])
                .min()
                .unwrap()
        };
        // The two 270° faces share a bearing. Only a strictly earlier
        // group trims their left edges. A 90° group is distinct.
        assert_eq!(
            awarded.iter().map(left).collect::<Vec<_>>(),
            [-300000, 10, 226205, 526215]
        );
        assert_eq!(super::super::footprint(&awarded).unwrap(), outline);
        assert_eq!(left(&faces[1]), 0);
        let line = Line {
            width_um: 420,
            pitch_um: 377,
        };
        assert_eq!(line.fit_working(226205).1, 377000);
        let input = Artifact::new(faces);
        let draft = AirLines(line)
            .run(&(
                Artifact::new((input.clone(), input)),
                Artifact::new(outline),
            ))
            .unwrap();
        assert_eq!(draft.passes[1].fitted_width_nm, 495380);

        let gap = vec![
            face(-300000, -11, 178000, true),
            face(0, 226205, 90000, true),
        ];
        assert_eq!(left(&air_groups(&gap, &gap).unwrap()[1]), 0);
    }

    #[test]
    fn restoring_fine_air_contours_cannot_reclaim_a_shared_bank() {
        let face = |l, r, h| {
            let area = vec![vec![[l, 0], [r, 0], [r, h], [l, h]]];
            BridgeSurface {
                detail: Some(Artifact::new(
                    geometry::FinePolygons::new(&area)
                        .project(|[x, y]| [x, y - 20])
                        .grid(),
                )),
                area: Artifact::new(area),
                direction: BridgeDirection(0),
                reverse_sweep: false,
            }
        };
        let mut assigned = face(0, 8000, 2950);
        assigned.detail = None;
        for input in [
            vec![face(0, 8000, 3400)],
            vec![face(0, 4000, 3400), face(4000, 8000, 3400)],
        ] {
            let air = air_groups(&input, &vec![assigned.clone()]).unwrap();
            let native = air[0].detail.as_ref().unwrap();
            let ys = native.working_rings().iter().flatten().map(|p| p[1]);
            // The winning edge has Studio's 0.1 µm margin. The untouched
            // side retains its original submicrometre displacement.
            assert_eq!(ys.clone().min(), Some(-20));
            assert_eq!(ys.max(), Some(294990));
        }
    }

    #[test]
    fn only_air_rows_consume_the_fine_bank() {
        use crate::BridgeCandidates;
        let area = Artifact::new(vec![vec![[0, 0], [8000, 0], [8000, 4000], [0, 4000]]]);
        let candidate = |margin| {
            let grid = geometry::FinePolygons::new(&area)
                .grow(margin)
                .unwrap()
                .grid();
            // The extra quarter micrometre on each side projects into the
            // same mask, but admits another fitted interval before clipping.
            assert_eq!(grid.polygons().into_regions().unwrap(), *area);
            Artifact::new(BridgeCandidates {
                external: Artifact::new(vec![BridgeSurface {
                    detail: Some(Artifact::new(grid)),
                    area: area.clone(),
                    direction: BridgeDirection(0),
                    reverse_sweep: false,
                }]),
                ..Default::default()
            })
        };
        let narrow = candidate(0.);
        let wider = candidate(0.25);
        assert_ne!(narrow.fingerprint(), wider.fingerprint());
        assert_eq!(
            BridgeCandidates::coverage(&narrow).fingerprint(),
            BridgeCandidates::coverage(&wider).fingerprint()
        );
        let rows = SpanLines(Line {
            width_um: 400,
            pitch_um: 400,
        });
        let draft = |c: &BridgeCandidates| rows.run(&(c.external.clone(), area.clone())).unwrap();
        let a = draft(&narrow);
        let b = draft(&wider);
        assert_eq!((a.lines(), b.lines()), (9, 10));
        assert_eq!(b.fine_islands(), 1);
    }

    #[test]
    fn a_reduced_air_turn_keeps_landings_and_cannot_shortcut_a_hole() {
        let area = Artifact::new(vec![
            vec![[0, 0], [5000, 0], [5000, 5000], [0, 5000]],
            vec![[2000, 2000], [2000, 3000], [3000, 3000], [3000, 2000]],
        ]);
        let surface = BridgeSurface {
            detail: Some(Artifact::new(geometry::FineRegions::from_regions(&area))),
            area: area.clone(),
            direction: BridgeDirection(0),
            reverse_sweep: false,
        };
        let draft = SpanLines(Line {
            width_um: 400,
            pitch_um: 400,
        })
        .run(&(Artifact::new(vec![surface]), area))
        .unwrap();
        let pass = &draft.passes[0];
        let turn = vec![[500, 1500], [2500, 1498], [4500, 1500]];
        let mut path = turn.clone();
        pass.simplify(&mut path, 12, |p| p[0] != 4500).unwrap();
        assert_eq!(path, turn);
        pass.simplify(&mut path, 12, |_| true).unwrap();
        assert_eq!(path, [turn[0], turn[2]]);
        let around = vec![[500, 2500], [1500, 1700], [3500, 1700], [4500, 2500]];
        let mut path = around.clone();
        pass.simplify(&mut path, 1000, |_| true).unwrap();
        assert_eq!(path, around);
    }

    #[test]
    fn fitting_keeps_the_gap_and_limits_the_spacing_in_a_narrow_pass() {
        let nominal = Line {
            width_um: 400,
            pitch_um: 450,
        };
        for (span, expected) in [(400, 450), (820, 540), (4670, 467)] {
            let (line, _) = nominal.fit(span);
            assert_eq!(line.pitch_um, expected);
            assert_eq!(line.pitch_um - line.width_um, 50);
        }
    }

    #[test]
    fn fitted_rows_use_the_integer_grid_before_rounding_the_positions() {
        // Seven intervals in 3157 µm. Studio truncates the spacing to 45,099
        // working units, then starts at (45,099 + 10) / 2 = 22,554 units.
        let area = Artifact::new(vec![vec![[0, 0], [8000, 0], [8000, 3157], [0, 3157]]]);
        let surfaces = Artifact::new(vec![BridgeSurface {
            detail: None,
            area: area.clone(),
            reverse_sweep: false,
            direction: BridgeDirection(0),
        }]);
        let stage = SpanLines(Line {
            width_um: 400,
            pitch_um: 450,
        });
        let draft = stage.run(&(surfaces, area)).unwrap();
        let pass = &draft.passes[0];
        let positions: Vec<_> = pass.clips.iter().map(|s| s[0][1]).collect();
        assert_eq!(positions, [226, 677, 1128, 1579, 2030, 2480, 2931]);
        assert_eq!(pass.line.width_um, 401);
        assert_eq!(pass.fitted_width_nm, 400_990);
        let joined = draft.connect(&Regions::new(), 0, |_, _| true).unwrap();
        assert_eq!(joined.fits.len(), joined.lines.paths.len());
        // A 10 nm change can leave every µm-grid endpoint untouched.
        // Only the independent fit projection should change its key.
        let mut distinct = draft;
        distinct.passes[0].fitted_width_nm -= 10;
        let other = distinct.connect(&Regions::new(), 0, |_, _| true).unwrap();
        assert_eq!(joined.lines.fingerprint(), other.lines.fingerprint());
        assert_ne!(joined.fits.fingerprint(), other.fits.fingerprint());
        assert!(joined.fits.iter().all(|f| f.width_nm == 400_990));
    }

    #[test]
    fn padded_islands_keep_the_extra_crossing_at_a_reentrant_corner() {
        let area = Artifact::new(vec![
            vec![
                [0, -2000],
                [5000, -2000],
                [5000, 280],
                [4700, 280],
                [4700, 422],
                [4600, 412],
                [4600, 650],
                [4500, 650],
                [4500, 2001],
                [0, 2001],
            ],
            vec![[9000, 0], [10000, 0], [10000, 1001], [9000, 1001]],
        ]);
        let surfaces = Artifact::new(vec![BridgeSurface {
            detail: None,
            area: area.clone(),
            reverse_sweep: false,
            direction: BridgeDirection(0),
        }]);
        let stage = SpanLines(Line {
            width_um: 400,
            pitch_um: 400,
        });
        let draft = stage.run(&(surfaces, area.clone())).unwrap();
        let pass = draft.passes.iter().find(|p| p.clips.len() == 10).unwrap();
        // Width 4001.2 µm, step 400.11 µm. Row six crosses the
        // short reverse slope of the inset as well as both side edges.
        assert!(matches!(pass.area, BridgeGrid::Working(_)));
        assert_eq!(pass.clips[5][0][1], 20055);
        let connected = draft.connect(&area, 0, |_, _| true).unwrap();
        let lengths: Vec<_> = connected
            .lines
            .paths
            .iter()
            .filter(|p| p.points[0][0] < 6000)
            .map(|p| {
                p.points
                    .array_windows()
                    .filter(|[a, b]| a[0].abs_diff(b[0]) > 3000)
                    .count()
            })
            .collect();
        assert_eq!(lengths, [6, 4]);
    }

    #[test]
    fn rounded_offsets_do_not_discard_full_length_boundary_rows() {
        let area = Artifact::new(vec![vec![[0, 0], [10_000, 0], [10_000, 4053], [0, 4053]]]);
        let surfaces = Artifact::new(vec![BridgeSurface {
            detail: None,
            area: area.clone(),
            reverse_sweep: false,
            direction: BridgeDirection(0),
        }]);
        let stage = SpanLines(Line {
            width_um: 400,
            pitch_um: 450,
        });
        let draft = stage.run(&(surfaces, area.clone())).unwrap();
        assert_eq!(draft.lines(), 9);
        let loose = draft.connect(&area, 0, |_, _| false).unwrap();
        assert_eq!(loose.lines.paths.len(), 9);
        for p in &loose.lines.paths {
            assert!(p.points[0][0].abs_diff(p.points[1][0]) > 9900);
        }
    }

    #[test]
    fn rows_follow_decreasing_full_bearing_across_groups() {
        let surface = |x, angle, reverse_sweep| BridgeSurface {
            detail: None,
            area: Artifact::new(vec![vec![
                [x, 0],
                [x + 4000, 0],
                [x + 4000, 3000],
                [x, 3000],
            ]]),
            direction: BridgeDirection(angle),
            reverse_sweep,
        };
        let surfaces = vec![
            surface(0, 3000, false),
            surface(5000, 177000, false),
            surface(10000, 3000, true),
        ];
        let footprint = Artifact::new(super::super::footprint(&surfaces).unwrap());
        let stage = SpanLines(Line {
            width_um: 400,
            pitch_um: 450,
        });
        let draft = stage.run(&(Artifact::new(surfaces), footprint)).unwrap();
        let bearings: Vec<_> = draft
            .passes
            .iter()
            .map(|p| (p.direction.0, p.reverse_sweep))
            .collect();
        assert_eq!(bearings, [(3000, true), (177000, false), (3000, false)]);
    }

    #[test]
    fn opposite_bearings_start_at_opposite_corners_before_path_ordering() {
        let area = Artifact::new(vec![vec![[0, 0], [10000, 0], [10000, 4053], [0, 4053]]]);
        let stage = SpanLines(Line {
            width_um: 400,
            pitch_um: 450,
        });
        let walk = |reverse_sweep| {
            let surface = BridgeSurface {
                detail: None,
                area: area.clone(),
                direction: BridgeDirection(0),
                reverse_sweep,
            };
            let draft = stage
                .run(&(Artifact::new(vec![surface]), area.clone()))
                .unwrap();
            let paths = draft.connect(&area, 0, |_, _| true).unwrap();
            assert_eq!(paths.lines.paths.len(), 1);
            assert_eq!(paths.directions, [BridgeDirection(0)]);
            assert_eq!(
                draft.sweep_degrees().next(),
                Some(if reverse_sweep { 180. } else { 0. })
            );
            paths.lines.paths[0].points.clone()
        };
        let (first, second) = (walk(false), walk(true));
        assert_ne!(first, second);
        assert_eq!(first.len(), second.len());
        for ([x, y], [u, v]) in first.into_iter().zip(second) {
            assert_eq!([x + u, y + v], [10000, 4053]);
        }
    }

    #[test]
    fn oblique_paths_stay_on_material_and_do_not_join_unsupported_turns() {
        let area = Artifact::new(vec![
            vec![[0, 0], [20000, 0], [20000, 15000], [0, 15000]],
            vec![[6000, 5000], [6000, 10000], [14000, 10000], [14000, 5000]],
        ]);
        let angle = BridgeDirection(31234);
        let surfaces = Artifact::new(vec![BridgeSurface {
            detail: None,
            area: area.clone(),
            reverse_sweep: false,
            direction: angle,
        }]);
        let stage = SpanLines(Line {
            width_um: 400,
            pitch_um: 450,
        });
        let draft = stage.run(&(surfaces, area.clone())).unwrap();
        let loose = draft.connect(&area, 0, |_, _| false).unwrap();
        let joined = draft.connect(&area, 0, |_, _| true).unwrap();
        assert_eq!(joined.directions, [angle]);
        assert!(joined.lines.paths.len() < loose.lines.paths.len());
        assert!(loose.lines.paths.iter().all(|p| p.points.len() == 2));
        for (seg, _) in joined.lines.segments() {
            assert!(geometry::covers(&area, seg).unwrap(), "{seg:?}");
        }
        let repeat = draft.connect(&area, 0, |_, _| true).unwrap();
        assert_eq!(joined.lines.fingerprint(), repeat.lines.fingerprint());
    }
}

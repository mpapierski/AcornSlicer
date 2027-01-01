// SPDX-License-Identifier: AGPL-3.0-only
//! Preserve the generated paths as a fallback. Only a complete, isolated
//! pass can be replaced. No links between passes, islands or closed loops.
use super::{SolidPath, SolidPaths, TurnClearance};
use crate::{
    Direction, Regions, Ring, WallPaths,
    bead::Line,
    connect::{RowBoundary, fitted_turns, solid_turns},
    geometry::{self, Insets},
    stages::Normalize,
};
use pipeline::{Artifact, LayerPort, Result, Stage};
use std::ops::Range;

/// The distance that lets rows fill an area, and the line they started from.
#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq)]
pub(crate) struct RowFit {
    pub nominal: Line,
    pub spacing_nm: i64,
}

#[derive(Hash, PartialEq, Eq)]
pub(super) enum Strategy {
    Strip,
    Raster,
    Fitted,
    Monotonic,
}

#[derive(Hash)]
struct Pass {
    range: Range<usize>,
    area: Regions,
    strategy: Strategy,
}

impl Pass {
    fn monotonic(&self, sub_top: &[Ring]) -> bool {
        self.strategy == Strategy::Monotonic
            || (self.strategy == Strategy::Fitted && sub_top.contains(&self.area[0]))
    }
}

#[derive(Default, Hash)]
pub struct SolidDraft {
    pub raw: SolidPaths,
    /// Ranges in the original component ID space. Continuity and seam
    /// opening preserve those IDs even when the path count changes.
    pub(crate) shared_surfaces: Vec<Range<usize>>,
    passes: Vec<Pass>,
    // Keyed by the first original path, independent of turn assembly.
    pub(crate) fits: Vec<(usize, RowFit)>,
}

/// A polygon union can leave two lobes joined at just one grid vertex.
/// Studio fits the pitch to a single expolygon. No finite-width turn can
/// pass through that vertex, so each lobe needs its own row bounds. Keep
/// the signed cycles intact so holes follow their enclosing component.
pub(super) fn fitted_islands(area: &[Ring]) -> Vec<Regions> {
    let mut cycles = Vec::with_capacity(area.len());
    for outline in area {
        let mut positions = std::collections::BTreeMap::new();
        let mut open = Ring::with_capacity(outline.len());
        for &p in outline {
            if let Some(&start) = positions.get(&p) {
                let cycle = open.split_off(start);
                for vertex in &cycle {
                    positions.remove(vertex);
                }
                if cycle.len() >= 3 {
                    cycles.push(cycle);
                }
            }
            positions.insert(p, open.len());
            open.push(p);
        }
        if open.len() >= 3 {
            cycles.push(open);
        }
    }
    geometry::components(&cycles)
}

impl SolidDraft {
    pub fn fitted_spacings_nm(&self) -> impl Iterator<Item = i64> + Clone + '_ {
        self.fits.iter().map(|(_, fit)| fit.spacing_nm)
    }

    /// Number of original solid surfaces split into multiple variable-width
    /// parts by clipping. The Studio router reads their component ranges.
    pub fn split_surfaces(&self) -> usize {
        self.shared_surfaces.len()
    }

    // Studio's FillRectilinear resets the nominal spacing for every
    // expolygon. A hole participates in its parent grid. A neighbouring
    // island has its own pitch, extrusion width and set of legal turns.
    pub(super) fn fitted_rows(
        &mut self,
        area: &Regions,
        direction: Direction,
        nominal: Line,
    ) -> Result<()> {
        nominal.validate()?;
        let vertical = direction == Direction::Vertical;
        let axis = usize::from(!vertical);
        for part in fitted_islands(area) {
            let positions = part[0].iter().map(|p| p[axis]);
            let (line, step_nm) =
                nominal.fit(positions.clone().max().unwrap() - positions.min().unwrap());
            let rows =
                geometry::lines(&part, vertical, line, geometry::Pattern::Fitted { step_nm })?;
            let start = self.raw.paths.len();
            self.raw.paths.extend(rows.into_iter().map(|row| SolidPath {
                component: Some(start),
                widths_um: Vec::new(),
                points: row.to_vec(),
                width_um: line.width_um,
                pass: start,
                vertical: false,
                monotonic: false,
                from_loop: false,
                floating: vec![false],
            }));
            if start != self.raw.paths.len() {
                self.fits.push((
                    start,
                    RowFit {
                        nominal,
                        spacing_nm: step_nm,
                    },
                ));
                self.record(start, part, Strategy::Fitted);
            }
        }
        Ok(())
    }

    pub(super) fn record(&mut self, start: usize, area: Regions, strategy: Strategy) {
        let paths = &self.raw.paths[start..];
        if paths.len() > usize::from(!matches!(strategy, Strategy::Fitted | Strategy::Monotonic))
            && paths.iter().all(|p| {
                p.pass == start
                    && p.widths_um.is_empty()
                    && p.points.len() == 2
                    && !p.from_loop
                    && p.width_um == paths[0].width_um
                    && p.vertical == paths[0].vertical
            })
        {
            self.passes.push(Pass {
                range: start..self.raw.paths.len(),
                area,
                strategy,
            });
        }
    }

    pub(super) fn bytes(&self) -> usize {
        self.raw.bytes()
            + self.shared_surfaces.capacity() * size_of::<Range<usize>>()
            + self.passes.capacity() * size_of::<Pass>()
            + self.fits.capacity() * size_of::<(usize, RowFit)>()
            + self
                .passes
                .iter()
                .map(|p| Normalize::bytes(&p.area))
                .sum::<usize>()
    }
}

pub(super) fn build(
    draft: &LayerPort<SolidDraft>,
    sub_top: Option<&LayerPort<Regions>>,
    contours: &LayerPort<super::grouping::SourceContours>,
    interior: &LayerPort<Regions>,
    walls: &LayerPort<WallPaths>,
    [first, normal]: [Line; 2],
    allowance: [TurnClearance; 2],
) -> LayerPort<SolidPaths> {
    let empty;
    let sub_top = match sub_top {
        Some(mask) => mask,
        None => {
            empty = draft.context("No sub-top pattern", |_, _| Vec::new());
            &empty
        }
    };
    draft
        .zip(sub_top)
        .zip(contours)
        .zip(&interior.zip(walls))
        .derive("Solid passes", |(input, bounds)| {
            let (draft, sub_top) = &*input.0;
            // Only fitted turns use native geometry. Keep it out of
            // the row clip, monotonic and projected raster keys.
            let mut native = std::collections::BTreeMap::new();
            if !input.1.is_empty() {
                for pass in &draft.passes {
                    if pass.strategy == Strategy::Fitted
                        && !pass.monotonic(sub_top)
                        && let Some(source) = input.1.get(&pass.area)
                    {
                        native.insert(pass.range.start, source.clone());
                    }
                }
            }
            (
                draft.clone(),
                draft
                    .passes
                    .iter()
                    .any(|p| p.strategy == Strategy::Strip)
                    .then(|| bounds.0.clone()),
                (!draft.passes.is_empty()).then(|| bounds.1.clone()),
                (!sub_top.is_empty()).then(|| sub_top.clone()),
                native,
            )
        })
        .map_first(Connect(first, allowance[0]), Connect(normal, allowance[1]))
}

/// Fit the bottom independently from buried solids. A wall-deviation edit
/// can change legal turns without regenerating the clips.
#[derive(Hash)]
struct BottomRows(Line);

impl Stage for BottomRows {
    type Input = (Artifact<Regions>, Artifact<Direction>);
    type Output = SolidDraft;
    const NAME: &'static str = "Bottom rows";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        format!("Monotonic · fit per island · {}", self.0)
    }
    fn run(&self, (area, axis): &Self::Input) -> Result<SolidDraft> {
        let mut draft = SolidDraft::default();
        draft.fitted_rows(area, **axis, self.0)?;
        for pass in &mut draft.passes {
            pass.strategy = Strategy::Monotonic;
        }
        Ok(draft)
    }
    fn bytes(out: &SolidDraft) -> usize {
        out.bytes()
    }
}

#[derive(Hash)]
struct BottomTurns(Line, TurnClearance);
impl Stage for BottomTurns {
    type Input = (Artifact<SolidDraft>, Option<Artifact<WallPaths>>);
    type Output = crate::InfillPaths;
    const NAME: &'static str = "Bottom turns";
    const VERSION: u32 = 7;
    fn settings(&self) -> String {
        format!(
            "Monotonic · {} · inset contour turns · {} µm fit",
            self.0, self.1.fit_um
        )
    }
    fn run(&self, (draft, walls): &Self::Input) -> Result<crate::InfillPaths> {
        let paths = Connect(self.0, self.1).run(&(
            draft.clone(),
            None,
            walls.clone(),
            None,
            Default::default(),
        ))?;
        let mut out = crate::InfillPaths {
            width_um: self.0.width_um,
            runs: vec![],
            segments: vec![],
        };
        for path in paths.paths {
            out.segments.extend(path.points.array_windows().copied());
            out.runs.push(crate::SkinRun {
                pass: path.pass,
                end: out.segments.len(),
                width_um: path.width_um,
            });
        }
        Ok(out)
    }
    fn bytes(out: &crate::InfillPaths) -> usize {
        crate::stages::Rectilinear::bytes(out)
    }
}

pub(crate) fn bottom(
    area: &LayerPort<Regions>,
    axis: &LayerPort<Direction>,
    walls: &LayerPort<WallPaths>,
    lines: [Line; 2],
    allowance: [TurnClearance; 2],
) -> (LayerPort<SolidDraft>, LayerPort<crate::InfillPaths>) {
    let draft = area
        .zip(axis)
        .map_first(BottomRows(lines[0]), BottomRows(lines[1]));
    let paths = draft
        .zip(walls)
        .derive("Bottom boundaries", |(draft, walls)| {
            (
                draft.clone(),
                (!draft.passes.is_empty()).then(|| walls.clone()),
            )
        })
        .map_first(
            BottomTurns(lines[0], allowance[0]),
            BottomTurns(lines[1], allowance[1]),
        );
    (draft, paths)
}

#[derive(Hash)]
struct Connect(Line, TurnClearance);

impl Stage for Connect {
    type Input = (
        Artifact<SolidDraft>,
        Option<Artifact<Regions>>,
        Option<Artifact<WallPaths>>,
        Option<Artifact<Regions>>,
        std::collections::BTreeMap<usize, Artifact<geometry::FineRegions>>,
    );
    type Output = SolidPaths;
    const NAME: &'static str = "Solid continuity";
    const VERSION: u32 = 10;
    fn settings(&self) -> String {
        format!(
            "{} · single-bead strips · inset contour turns · {} µm fit",
            self.0, self.1.fit_um
        )
    }
    fn run(&self, (draft, interior, walls, sub_top, native): &Self::Input) -> Result<SolidPaths> {
        let Some(walls) = walls else {
            return Ok(draft.raw.clone());
        };
        let raw = &draft.raw.paths;
        let mut paths = Vec::with_capacity(raw.len());
        let mut start = 0;
        for pass in &draft.passes {
            paths.extend_from_slice(&raw[start..pass.range.start]);
            let source = &raw[pass.range.clone()];
            let first = &source[0];
            let line = Line {
                width_um: first.width_um,
                pitch_um: first.width_um - (self.0.width_um - self.0.pitch_um),
            };
            let monotonic = pass.monotonic(sub_top.as_deref().map_or(&[], Vec::as_slice));
            let replacement = match pass.strategy {
                Strategy::Fitted | Strategy::Monotonic => {
                    let clips = crate::InfillPaths {
                        runs: Vec::new(),
                        width_um: line.width_um,
                        segments: source.iter().map(|p| [p.points[0], p.points[1]]).collect(),
                    };
                    let boundary = if monotonic {
                        RowBoundary::Monotonic(&pass.area)
                    } else if let Some(raw) = native.get(&pass.range.start) {
                        RowBoundary::Native(raw)
                    } else {
                        RowBoundary::Fitted(&pass.area)
                    };
                    let strokes = fitted_turns(&clips, boundary, walls, self.0, line, self.1)?;
                    (!strokes.chains.is_empty()).then_some(strokes.chains)
                }
                Strategy::Raster => {
                    let rows: Vec<_> = source.iter().map(|p| [p.points[0], p.points[1]]).collect();
                    solid_turns(line, &rows, &pass.area, walls)?
                }
                Strategy::Strip => {
                    let interior = interior.as_ref().ok_or("Missing strip boundary")?;
                    strip(&pass.area, interior, walls, line)?.map(|path| vec![path])
                }
            };
            if let Some(chains) = replacement {
                paths.extend(chains.into_iter().map(|points| SolidPath {
                    component: first.component,
                    widths_um: Vec::new(),
                    floating: vec![false; points.len() - 1],
                    points,
                    pass: first.pass,
                    width_um: first.width_um,
                    vertical: first.vertical,
                    monotonic,
                    from_loop: false,
                }));
            } else {
                paths.extend(source.iter().cloned().map(|mut path| {
                    path.monotonic = monotonic;
                    path
                }));
            }
            start = pass.range.end;
        }
        paths.extend_from_slice(&raw[start..]);
        Ok(SolidPaths {
            paths,
            transverse_islands: draft.raw.transverse_islands,
        })
    }
    fn bytes(out: &SolidPaths) -> usize {
        out.bytes()
    }
}

fn area2(rings: &Regions) -> i128 {
    rings.iter().map(|r| geometry::twice_area(r)).sum()
}

// Follow the post-wall boundary, including the inside of a hole. Offsetting
// the strip itself by half its spacing would erase it. A constant-width
// centreline is appropriate only where one bead accounts for the strip.
fn strip(
    area: &Regions,
    interior: &Regions,
    walls: &WallPaths,
    line: Line,
) -> Result<Option<Ring>> {
    let Line {
        width_um: width,
        pitch_um: pitch,
    } = line;
    if area.len() != 1 || pitch < 2 {
        return Ok(None);
    }
    let mut candidate = None;
    for ring in Insets::new(interior).at((pitch + 1) / 2)? {
        for path in geometry::clip_contour(&ring, area)? {
            if candidate.is_some() || path.first() == path.last() {
                return Ok(None);
            }
            candidate = Some(path);
        }
    }
    let Some(mut path) = candidate else {
        return Ok(None);
    };
    // Reserve space for the round caps at the two free ends. Insetting the
    // whole strip to shorten the ends would split curved, tapering bands.
    for _ in 0..2 {
        super::trim_end(&mut path, pitch as f64 / 3.);
        path.reverse();
    }
    let tolerance = (pitch / 40).max(1);
    let path = geometry::simplify_open(&path, tolerance as f64);
    if path.len() < 2 || !geometry::covers_path(area, &path)? {
        return Ok(None);
    }
    for (i, &edge) in path.array_windows().enumerate() {
        if edge[0] == edge[1]
            || path[..i]
                .array_windows()
                .any(|&prior| geometry::closer_than(prior, edge, 1))
            || walls.loops.iter().any(|wall| {
                let gap = ((wall.width_um + width) / 2 - (width - pitch) - pitch / 16 - 2)
                    .max((wall.width_um.max(width) + 1) / 2);
                geometry::edges(&wall.points).any(|s| geometry::closer_than(edge, s, gap))
            })
        {
            return Ok(None);
        }
    }
    let footprint = geometry::stroke_area(&path, pitch)?;
    let target = area2(area);
    // Most of the nominal footprint must coincide with the strip. Reject
    // missing material that could fit an independent narrow track and limit
    // any protrusion into the neighbouring fill to a third of a pitch.
    for (delta, radius) in [
        (geometry::difference(area, &footprint)?, pitch * 3 / 8),
        (geometry::difference(&footprint, area)?, (pitch + 5) / 6),
    ] {
        if area2(&delta) * 12 > target || !Insets::new(&delta).at(radius)?.is_empty() {
            return Ok(None);
        }
    }
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Wall, geometry::Pattern};

    const LINE: Line = Line {
        width_um: 440,
        pitch_um: 400,
    };

    fn rect(x: i64, y: i64, right: i64, top: i64) -> Ring {
        vec![[x, y], [right, y], [right, top], [x, top]]
    }

    #[test]
    fn native_contours_only_invalidate_fitted_turns_that_read_them() {
        use pipeline::{Engine, LayerId, LayerSchedule, LayerStack, Port};
        use std::{hash::Hash, sync::atomic::AtomicBool};

        fn layer<T: Hash + Send + Sync + 'static>(value: T) -> LayerPort<T> {
            let schedule = LayerSchedule::new(vec![200]).unwrap();
            let stack = LayerStack::new(schedule, vec![Artifact::new(value)]).unwrap();
            Port::source("Stack", Artifact::new(stack)).layers()
        }

        let engine = Engine::new(1 << 20);
        let area = vec![rect(0, 0, 8000, 4000)];
        let mut rows = SolidDraft::default();
        rows.fitted_rows(&area, Direction::Vertical, LINE).unwrap();
        let draft = layer(rows);
        let mask = layer(area.clone());
        let walls = layer(WallPaths { loops: vec![] });

        // All versions clip the same rows. Only the ordinary fitted
        // sweep reads the bank before projection to the object grid.
        for (shift, monotonic, misses) in [
            (0, false, 1),
            (10, false, 1),
            (0, false, 0),
            (0, true, 1),
            (10, true, 0),
        ] {
            let native = geometry::FinePolygons::new(&area)
                .project(|[x, y]| [x + shift, y])
                .grid();
            assert_eq!(native.polygons().into_regions().unwrap(), area);
            let contours = [(area.clone(), Artifact::new(native))].into();
            let paths = build(
                &draft,
                monotonic.then_some(&mask),
                &layer(contours),
                &mask,
                &walls,
                [LINE; 2],
                [TurnClearance::default(); 2],
            );
            let r = engine
                .evaluate(&paths.at(LayerId(0)), &AtomicBool::new(false))
                .unwrap();
            assert!(!r.value.paths.is_empty());
            assert_eq!(r.stats(&paths.node).computed, misses);
        }
    }

    #[test]
    fn a_point_contact_cannot_change_row_spacing_or_connect_two_islands() {
        let mut hole = rect(1200, 1000, 2200, 1800);
        hole.reverse();
        let joined = vec![
            vec![
                [0, 0],
                [4150, 0],
                [4150, 3000],
                [5850, 3000],
                [5850, 5600],
                [4150, 5600],
                [4150, 3000],
                [0, 3000],
            ],
            hole.clone(),
        ];
        let separate = vec![rect(0, 0, 4150, 3000), rect(4150, 3000, 5850, 5600), hole];
        let components = fitted_islands(&joined);
        assert_eq!(components.len(), 2);
        assert_eq!(components[1].len(), 2);
        assert_eq!(geometry::area_mm2(&joined), geometry::area_mm2(&separate));
        let rows = |area| {
            let mut draft = SolidDraft::default();
            draft.fitted_rows(area, Direction::Vertical, LINE).unwrap();
            draft
                .raw
                .paths
                .into_iter()
                .map(|p| (p.points, p.width_um))
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(&joined), rows(&separate));
    }

    #[test]
    fn monotonic_bottom_rounds_a_notch_on_the_same_scanline() {
        let area = Artifact::new(vec![vec![
            [0, 0],
            [5000, 0],
            [5000, 250],
            [7000, 250],
            [7000, 0],
            [12000, 0],
            [12000, 4250],
            [0, 4250],
        ]]);
        let draft = Artifact::new(
            BottomRows(LINE)
                .run(&(area.clone(), Artifact::new(Direction::Horizontal)))
                .unwrap(),
        );
        let build = |loops| {
            BottomTurns(LINE, TurnClearance::default())
                .run(&(draft.clone(), Some(Artifact::new(WallPaths { loops }))))
                .unwrap()
        };
        let paths = build(vec![]);
        // The clipped row starts on each side of the notch. The inner
        // contour can join the two by going around its end.
        let around = |paths: &crate::InfillPaths| {
            paths.edges().any(|([p, q], _)| {
                p[1] == 449 && q[1] == 449 && p[0].min(q[0]) < 5000 && p[0].max(q[0]) > 7000
            })
        };
        assert!(around(&paths));
        for (edge, _) in paths.edges() {
            assert!(geometry::covers(&area, edge).unwrap());
        }
        let blocked = build(vec![crate::Wall {
            points: rect(5800, 0, 6200, 300),
            width_um: 440,
            depth: 1,
        }]);
        assert!(!around(&blocked));
        assert!(blocked.runs.len() > paths.runs.len());
    }

    #[test]
    fn monotonic_bottom_keeps_turns_and_fitted_widths_on_their_own_island() {
        let area = Artifact::new(vec![rect(0, 0, 8390, 8390), rect(12000, 0, 16260, 4260)]);
        for axis in [Direction::Horizontal, Direction::Vertical] {
            let draft = BottomRows(LINE)
                .run(&(area.clone(), Artifact::new(axis)))
                .unwrap();
            let generated = draft.raw.paths.len();
            let walls = Artifact::new(WallPaths { loops: vec![] });
            let paths = BottomTurns(LINE, TurnClearance::default())
                .run(&(Artifact::new(draft), Some(walls)))
                .unwrap();
            assert_eq!(paths.runs.len(), 2);
            assert_ne!(paths.run(0).1, paths.run(1).1);
            let across = usize::from(axis == Direction::Horizontal);
            let mut rows = 0;
            let mut edges = paths.edges();
            for index in 0..paths.runs.len() {
                let (chain, width) = paths.run(index);
                let mut last = None;
                let mut prior = None;
                for &edge @ [a, b] in chain {
                    assert!(last.is_none_or(|p| p == a));
                    assert_eq!(edges.next(), Some((edge, width)));
                    assert!(geometry::covers(&area, edge).unwrap());
                    if a[across] == b[across] {
                        let position = if across == 0 { -a[0] } else { a[1] };
                        assert!(prior.is_none_or(|p| p < position));
                        prior = Some(position);
                        rows += 1;
                    }
                    last = Some(b);
                }
            }
            assert_eq!(rows, generated);
            assert_eq!(edges.next(), None);
        }
    }

    #[test]
    fn fitted_grid_is_local_to_each_island_and_never_joins_across_a_hole() {
        let mut hole = rect(2600, 2600, 5200, 5200);
        hole.reverse();
        let area = vec![rect(0, 0, 8390, 8390), hole, rect(12000, 0, 16260, 4260)];
        for direction in [Direction::Horizontal, Direction::Vertical] {
            let mut rows = SolidDraft::default();
            rows.fitted_rows(&area, direction, LINE).unwrap();
            assert_eq!(rows.passes.len(), 2);
            let input = (
                Artifact::new(rows),
                None,
                Some(Artifact::new(WallPaths { loops: vec![] })),
                None,
                Default::default(),
            );
            let connected = Connect(LINE, TurnClearance::default()).run(&input).unwrap();
            assert_eq!(
                connected,
                Connect(LINE, TurnClearance::default()).run(&input).unwrap()
            );
            assert!(connected.paths.len() < input.0.raw.paths.len() / 2);
            let mut widths = std::collections::BTreeSet::new();
            for path in &connected.paths {
                assert!(geometry::covers_path(&area, &path.points).unwrap());
                assert_eq!(path.points.len(), path.floating.len() + 1);
                widths.insert(path.width_um);
            }
            assert_eq!(widths.len(), 2);
        }
    }

    #[test]
    fn a_single_bead_follows_both_returns_and_respects_printed_walls() {
        let interior = vec![rect(0, 0, 20_000, 20_000)];
        let strip_area = vec![vec![
            [0, 0],
            [20_000, 0],
            [20_000, 10_000],
            [19_600, 10_000],
            [19_600, 400],
            [400, 400],
            [400, 10_000],
            [0, 10_000],
        ]];
        let mut walls = WallPaths {
            loops: vec![Wall {
                points: rect(-200, -200, 20_200, 20_200),
                depth: 0,
                width_um: 440,
            }],
        };
        let fit = |walls: &WallPaths| strip(&strip_area, &interior, walls, LINE).unwrap();
        let path = fit(&walls).unwrap();
        assert_eq!(path, [[200, 9867], [200, 200], [19800, 200], [19800, 9867]]);
        assert_eq!(fit(&walls), Some(path));
        walls.loops[0].points = rect(-200, -30, 20_200, 20_200);
        assert!(fit(&walls).is_none());
        // A branch into the middle of the object needs its own material.
        let mut branched = strip_area;
        branched.push(rect(9_800, 0, 10_200, 9_000));
        let branched = geometry::normalize(&branched).unwrap();
        assert!(
            strip(&branched, &interior, &WallPaths { loops: vec![] }, LINE)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn turns_keep_each_row_once_on_both_axes_and_stay_out_of_holes_and_other_islands() {
        let mut hole = rect(3000, 3000, 7000, 7000);
        hole.reverse();
        let area = vec![
            rect(0, 0, 10_000, 10_000),
            hole,
            rect(11_000, 0, 15_000, 10_000),
        ];
        let walls = WallPaths { loops: vec![] };
        for vertical in [false, true] {
            let rows = geometry::lines(&area, vertical, LINE, Pattern::Solid).unwrap();
            let connected = solid_turns(LINE, &rows, &area, &walls).unwrap().unwrap();
            assert!(connected.len() < rows.len() / 2);
            assert_eq!(
                solid_turns(LINE, &rows, &area, &walls).unwrap().unwrap(),
                connected
            );
            let axis = usize::from(vertical);
            let mut observed = vec![0; rows.len()];
            for path in connected {
                assert!(geometry::covers_path(&area, &path).unwrap());
                assert!(path.iter().all(|p| p[0] <= 10_000) || path.iter().all(|p| p[0] >= 11_000));
                for &[a, b] in path.array_windows() {
                    assert_ne!(a, b);
                    if a[axis] == b[axis] {
                        assert!((a[1 - axis] - b[1 - axis]).abs() <= LINE.pitch_um);
                    } else {
                        let index = rows
                            .iter()
                            .position(|&[lo, hi]| {
                                a[1 - axis] == lo[1 - axis]
                                    && b[1 - axis] == lo[1 - axis]
                                    && a.min(b) >= lo
                                    && a.max(b) <= hi
                            })
                            .unwrap();
                        observed[index] += 1;
                    }
                }
            }
            assert!(observed.iter().all(|&count| count == 1));
        }
    }

    #[test]
    fn dense_turns_reject_a_wall_that_moves_into_the_inset() {
        let area = vec![rect(0, 0, 5000, 3000)];
        let rows = [500, 900, 1300].map(|y| [[-60, y], [5060, y]]);
        let mut walls = WallPaths {
            loops: vec![Wall {
                points: rect(-200, -200, 5200, 3200),
                depth: 0,
                width_um: LINE.width_um,
            }],
        };
        let paths = solid_turns(LINE, &rows, &area, &walls).unwrap().unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].first(), Some(&rows[0][1]));
        assert_eq!(paths[0].last(), Some(&rows[2][0]));
        walls.loops[0].points = rect(-30, -200, 5030, 3200);
        assert!(solid_turns(LINE, &rows, &area, &walls).unwrap().is_none());
    }

    #[test]
    fn grazing_rows_keep_their_full_anchors_and_missing_rows_are_never_skipped() {
        let area = vec![rect(0, 0, 5000, 3000)];
        let walls = WallPaths { loops: vec![] };
        let rows = [100, 500, 900, 1700, 2100].map(|y| [[0, y], [5000, y]]);
        let paths = solid_turns(LINE, &rows, &area, &walls).unwrap().unwrap();
        assert_eq!(paths.len(), 3);
        assert!(paths.iter().any(|p| *p == rows[0]));
        assert!(
            paths
                .iter()
                .all(|p| p.iter().all(|x| x[1] <= 900) || p.iter().all(|x| x[1] >= 1700))
        );
        assert!(
            solid_turns(LINE, &[rows[2], rows[3]], &area, &walls)
                .unwrap()
                .is_none()
        );
    }
}

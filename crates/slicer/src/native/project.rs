// SPDX-License-Identifier: AGPL-3.0-only
//! Strokes in whole micrometres, sorted by what they are, as the rest of the plan reads them.
use super::route::{Start, Strand, Strokes};
use super::{Object, Surfaces, walls::Inside};
use crate::stages::{Normalize, Wall};
use crate::{
    BridgeLines, BridgePath, ConnectedInfill, Fill, GapPath, GapPaths, InfillPaths, LocalOrder,
    LocalPath, Placement, Point, Regions, Segment, SkinRun, SolidPath, SolidPaths, WallBeads,
    WallPaths, WallStart, WallStarts, geometry,
};
use clipper6::ExPolygons;
use pipeline::{Artifact, LayerPort, Port, Result, Stage};
use studio::extrusion::{Path, Role};
use studio::motion::Overhangs;
use studio::order::{Part, Stroke};
use studio::surfaces::Kind;

/// The paths of a layer. `order` prints them from the first to the last.
#[derive(Hash)]
pub(crate) struct Projected {
    pub walls: Artifact<WallPaths>,
    pub starts: Artifact<Vec<WallStart>>,
    pub beads: Artifact<WallBeads>,
    pub gaps: Artifact<GapPaths>,
    pub top: Artifact<InfillPaths>,
    pub bottom: Artifact<InfillPaths>,
    pub solids: Artifact<SolidPaths>,
    pub sparse: Artifact<ConnectedInfill>,
    pub clips: Artifact<InfillPaths>,
    pub internal: Artifact<BridgeLines>,
    pub external: Artifact<BridgeLines>,
    pub order: Artifact<LocalOrder>,
    /// One for each deposit of `order`.
    pub strands: Artifact<Vec<Strand>>,
}

/// From the coordinates of an object to micrometres on the plate and back to those of the
/// object, so that every point is rounded where it is printed.
struct Grid {
    /// `m_origin`, which is zero for brims, and the offset of the nozzle, in millimetres.
    origin: [f64; 2],
    nozzle: [f64; 2],
    offset: Point,
}

impl Grid {
    fn new(placement: &Placement, nozzle: Point) -> Result<Self> {
        let shift = placement.shift()?;
        let origin = [shift.x, shift.y].map(|v| studio::unscale(v.into()));
        let [x, y] = placement.offset_um()?;
        Ok(Self {
            origin,
            nozzle: nozzle.map(|um| um as f64 / 1000.),
            offset: [x - nozzle[0], y - nozzle[1]],
        })
    }

    /// `point_to_gcode()` and the rounding of the G-code writer.
    fn point(&self, p: clipper6::Point) -> Point {
        let mm = [p.x, p.y].map(|v| studio::unscale(v.into()));
        std::array::from_fn(|i| {
            let printed = mm[i] + self.origin[i] - self.nozzle[i];
            (printed * 1000.).round() as i64 - self.offset[i]
        })
    }
}

/// One edge of a stroke and the path that it belongs to.
struct Edge<'a> {
    start: Start,
    from: Point,
    to: Point,
    path: &'a Path,
    volume: f64,
}

impl Edge<'_> {
    fn over_air(&self) -> bool {
        self.path.role == Role::OverhangPerimeter
    }
}

fn millimetres(a: clipper6::Point, b: clipper6::Point) -> f64 {
    studio::unscale(clipper6::Line::new(a, b).length())
}

/// The edges of a stroke that are not empty in micrometres, between the points that the
/// G-code writer prints. Studio has lines for the others, but they do not move and are too
/// short to count. Within an arc they go to its other edges. An arc that ends where it starts
/// is such a line too.
///
/// `end` is where the paths before end and where that was printed. An arc may end a unit away
/// from the last of its points, but the next path goes on from there if it starts at that point.
fn edges<'a>(
    stroke: &'a Stroke,
    grid: &Grid,
    end: &mut Option<(clipper6::Point, Point)>,
) -> Vec<Edge<'a>> {
    let mut out: Vec<Edge> = Vec::new();
    let (mut last, mut at) = end.map_or_else(Default::default, |(last, at)| (Some(last), at));
    let mut start = Start::Stroke;
    for path in &stroke.paths {
        let points = &path.polyline.points;
        let jumps = last != points.first().copied();
        if jumps {
            at = points.first().map_or(at, |&p| grid.point(p));
        }
        if start == Start::On && (jumps || path.no_extrusion) {
            start = Start::Jump;
        }
        last = points.last().copied();
        if path.no_extrusion {
            at = last.map_or(at, |p| grid.point(p));
            continue;
        }
        for fit in parts(path) {
            let started = out.len();
            let mut lost = 0.;
            let line = |i: usize| millimetres(points[i - 1], points[i]);
            // An arc is longer than the line through its points.
            let bent = fit.arc.map_or(1., |arc| {
                let straight = (fit.start + 1..=fit.end).map(line).sum::<f64>();
                if straight > 0. { studio::unscale(arc.length) / straight } else { 1. }
            });
            let end = fit.arc.map(|arc| grid.point(arc.end));
            // `_extrude()` leaves out what is too short.
            let printed = |i: usize| {
                fit.arc.map_or_else(|| line(i), |arc| studio::unscale(arc.length)) >= clipper6::EPSILON
            };
            for i in (fit.start + 1..=fit.end).filter(|&i| printed(i)) {
                let volume = path.mm3_per_mm * (line(i) * bent);
                let to = end.filter(|_| i == fit.end).unwrap_or_else(|| grid.point(points[i]));
                // An arc is over once it has reached its end.
                let over = i > fit.start + 1 && Some(at) == end;
                if at == to || over {
                    match out[started..].last_mut() {
                        _ if fit.arc.is_none() => {}
                        Some(before) => before.volume += volume,
                        None => lost += volume,
                    }
                    continue;
                }
                let start = std::mem::replace(&mut start, Start::On);
                let volume = volume + std::mem::take(&mut lost);
                out.push(Edge { start, from: at, to, path, volume });
                at = to;
            }
        }
    }
    *end = last.map(|last| (last, at));
    out
}

fn parts(path: &Path) -> Vec<studio::arcs::Fit> {
    if path.fitting.is_empty() {
        let end = path.polyline.points.len().saturating_sub(1);
        vec![studio::arcs::Fit { start: 0, end, arc: None }]
    } else {
        path.fitting.clone()
    }
}

fn micrometres(width: f32) -> i64 {
    (f64::from(width) * 1000.).round() as i64
}

fn points(edges: &[Edge]) -> Vec<Point> {
    let first = edges.first().map(|e| e.from);
    first.into_iter().chain(edges.iter().map(|e| e.to)).collect()
}

/// Paths as they come, before they are shared.
#[derive(Default)]
struct Sorter {
    walls: Vec<Wall>,
    starts: Vec<WallStart>,
    beads: Vec<Segment>,
    bead_width: Option<i64>,
    gaps: GapPaths,
    top: Vec<Segment>,
    top_runs: Vec<SkinRun>,
    top_passes: usize,
    bottom: Vec<Segment>,
    bottom_runs: Vec<SkinRun>,
    solids: SolidPaths,
    sparse: Vec<Vec<Point>>,
    sparse_width: i64,
    bridges: [BridgeLines; 2],
    order: LocalOrder,
    strands: Vec<Strand>,
    /// Where the last stroke ended.
    end: Option<(clipper6::Point, Point)>,
}

impl Sorter {
    fn line(&mut self, fill: Fill, index: usize) {
        self.order.push(LocalPath::Line { fill, index, reverse: false });
    }

    fn stroke(&mut self, stroke: &Stroke, grid: &Grid) {
        let edges = edges(stroke, grid, &mut self.end);
        let Some(first) = edges.first() else { return };
        self.strands.extend(edges.iter().map(|e| Strand {
            start: e.start,
            role: e.path.role,
            volume_mm3: e.volume,
            mm3_per_mm: e.path.mm3_per_mm,
            overhang_degree: e.path.overhang_degree,
            smooth_speed: e.path.smooth_speed,
        }));
        let width = micrometres(first.path.width);
        match first.path.role {
            // Studio sometimes jumps within a loop.
            _ if stroke.part == Part::Wall && stroke.is_loop() => {
                for run in edges.chunk_by(|a, b| a.to == b.from) {
                    let mut widths = run.iter().filter(|e| !e.over_air()).map(|e| micrometres(e.path.width));
                    let first = widths.next();
                    if widths.all(|width| Some(width) == first) {
                        self.wall(run);
                    } else {
                        // Around a hole that leaves no room for a loop.
                        self.thin(run, Fill::ThinWall, true);
                    }
                }
            }
            Role::TopSolidInfill => self.rows(stroke, &edges),
            Role::BottomSurface => {
                self.line(Fill::Bottom, self.bottom_runs.len());
                self.bottom.extend(edges.iter().map(|e| [e.from, e.to]));
                let pass = self.bottom_runs.len();
                self.bottom_runs.push(SkinRun { pass, end: self.bottom.len(), width_um: width });
            }
            Role::InternalInfill => {
                self.line(Fill::Sparse, self.sparse.len());
                self.sparse_width = width;
                self.sparse.push(points(&edges));
            }
            Role::BridgeInfill => {
                // Only bridges over sparse infill are as thick as the nozzle.
                let internal = first.path.round;
                let fill = if internal { Fill::InternalBridge } else { Fill::Bridge };
                let bridges = &mut self.bridges[usize::from(internal)];
                bridges.paths.push(BridgePath { points: points(&edges), width_um: width });
                let index = bridges.paths.len() - 1;
                self.line(fill, index);
            }
            Role::SolidInfill | Role::FloatingVerticalShell => {
                self.line(Fill::Solid, self.solids.paths.len());
                let widths_um = edges.iter().map(|e| micrometres(e.path.width)).collect();
                self.solids.paths.push(SolidPath {
                    points: points(&edges),
                    widths_um,
                    width_um: width,
                    component: None,
                    pass: self.solids.paths.len(),
                    vertical: first.path.role == Role::FloatingVerticalShell,
                    monotonic: false,
                    from_loop: stroke.is_loop(),
                    floating: edges.iter().map(|e| e.path.floating).collect(),
                });
            }
            // Brims, paths between walls, and walls too thin for a loop.
            role => {
                let fill = match role {
                    Role::Brim => Fill::Brim,
                    _ if role.is_perimeter() => Fill::ThinWall,
                    _ => Fill::Gap,
                };
                self.thin(&edges, fill, stroke.is_loop());
            }
        }
    }

    /// A line whose width can change.
    fn thin(&mut self, edges: &[Edge], fill: Fill, from_loop: bool) {
        self.line(fill, self.gaps.paths.len());
        let same = |i: usize| {
            let (a, b) = (edges[i - 1].path, edges[i].path);
            !std::ptr::eq(a, b) && micrometres(a.width) == micrometres(b.width)
        };
        self.gaps.paths.push(GapPath {
            fill,
            from_loop,
            points: points(edges),
            widths_um: edges.iter().map(|e| micrometres(e.path.width)).collect(),
            equal_width_breaks: (1..edges.len()).filter(|&i| same(i)).collect(),
        });
    }

    fn wall(&mut self, edges: &[Edge]) {
        let mut points = points(edges);
        let (entry, exit) = (points[0], points[points.len() - 1]);
        if entry == exit {
            points.pop();
        }
        let supported = edges.iter().find(|e| !e.over_air());
        let inner = supported.is_some_and(|e| e.path.role == Role::Perimeter);
        for edge in edges.iter().filter(|e| e.over_air()) {
            self.bead_width = Some(micrometres(edge.path.width));
            self.beads.push([edge.from, edge.to]);
        }
        self.order.push(LocalPath::Wall { index: self.walls.len(), seam: 0 });
        self.walls.push(Wall {
            width_um: micrometres(supported.unwrap_or(&edges[0]).path.width),
            depth: inner.into(),
            points,
        });
        self.starts.push(WallStart {
            edge: 0,
            entry,
            exit,
            segments: edges.len(),
            reversed: false,
        });
    }

    /// Rows of a top surface. Those of one stroke are linked by moves without material.
    fn rows(&mut self, stroke: &Stroke, edges: &[Edge]) {
        let mut edges = edges.iter().peekable();
        for path in &stroke.paths {
            while let Some(edge) = edges.next_if(|e| std::ptr::eq(e.path, path)) {
                self.line(Fill::Top, self.top.len());
                self.top.push([edge.from, edge.to]);
                self.top_runs.push(SkinRun {
                    pass: self.top_passes,
                    end: self.top.len(),
                    width_um: micrometres(path.width),
                });
            }
        }
        self.top_passes += 1;
    }

    fn finish(mut self) -> Projected {
        self.beads.sort_unstable();
        self.beads.dedup();
        let skin = |runs: Vec<SkinRun>, segments| Artifact::new(InfillPaths {
            width_um: runs.first().map_or(0, |run| run.width_um),
            runs,
            segments,
        });
        let sparse = ConnectedInfill { width_um: self.sparse_width, turns: 0, chains: self.sparse };
        let clips = InfillPaths {
            runs: Vec::new(),
            width_um: self.sparse_width,
            segments: sparse.segments().collect(),
        };
        let beads = self.bead_width.map_or_else(WallBeads::default, |width_um| {
            WallBeads::new(self.beads, width_um)
        });
        let [external, internal] = self.bridges.map(Artifact::new);
        Projected {
            walls: Artifact::new(WallPaths { loops: self.walls }),
            starts: Artifact::new(self.starts),
            beads: Artifact::new(beads),
            gaps: Artifact::new(self.gaps),
            top: skin(self.top_runs, self.top),
            bottom: skin(self.bottom_runs, self.bottom),
            solids: Artifact::new(self.solids),
            sparse: Artifact::new(sparse),
            clips: Artifact::new(clips),
            internal,
            external,
            order: Artifact::new(self.order),
            strands: Artifact::new(self.strands),
        }
    }
}

/// Strokes on the grid of the rest of the plan.
#[derive(Hash)]
struct Project {
    /// Offset of the nozzle, in micrometres.
    nozzle: Point,
}

impl Stage for Project {
    type Input = (Artifact<Strokes>, Artifact<Placement>);
    type Output = Projected;
    const NAME: &'static str = "Deposited paths";
    const VERSION: u32 = 6;
    fn settings(&self) -> String {
        "Rounded to 1 µm on the plate".into()
    }
    fn run(&self, (strokes, placement): &Self::Input) -> Result<Projected> {
        let grid = Grid::new(placement, self.nozzle)?;
        let plate = Grid { origin: [0.; 2], ..grid };
        let mut out = Sorter::default();
        let mut on_plate = false;
        for stroke in &strokes.strokes {
            let brim = stroke.part == Part::Brim;
            if std::mem::replace(&mut on_plate, brim) != brim {
                out.end = None;
            }
            out.stroke(stroke, if brim { &plate } else { &grid });
        }
        Ok(out.finish())
    }
    fn bytes(out: &Projected) -> usize {
        let segment = size_of::<Segment>();
        let ring = |points: &Vec<Point>| points.capacity() * size_of::<Point>();
        size_of::<Projected>()
            + crate::stages::path_bytes(&out.walls)
            + out.starts.capacity() * size_of::<WallStart>()
            + out.beads.bytes()
            + out.gaps.bytes()
            + (out.top.segments.capacity() + out.bottom.segments.capacity()) * segment
            + out.solids.bytes()
            + out.sparse.chains.iter().map(ring).sum::<usize>()
            + out.clips.segments.capacity() * segment
            + out.internal.bytes()
            + out.external.bytes()
            + out.order.capacity() * size_of::<LocalPath>()
            + out.strands.capacity() * size_of::<Strand>()
    }
}

fn regions<'a>(areas: impl Iterator<Item = &'a clipper6::ExPolygon>) -> Regions {
    let ring = |ring: &clipper6::Polygon| -> crate::Ring {
        ring.points.iter().map(|p| [i64::from(p.x), i64::from(p.y)]).collect()
    };
    let rings: Vec<_> = areas.flat_map(|area| area.contours()).map(ring).collect();
    // Only drawn, so an area that cannot be drawn is not an error.
    let fine = geometry::FineRegions::material(&rings).unwrap_or_default();
    fine.polygons().into_regions().unwrap_or_default()
}

fn areas(areas: &ExPolygons) -> Artifact<Regions> {
    Artifact::new(regions(areas.iter()))
}

fn of_kinds(surfaces: &Surfaces, kinds: &[Kind]) -> Artifact<Regions> {
    let shown = surfaces.0.iter().filter(|s| kinds.contains(&s.kind));
    Artifact::new(regions(shown.map(|s| &s.expolygon)))
}

fn drawn_bytes<const N: usize>(areas: [&Artifact<Regions>; N]) -> usize {
    areas.into_iter().map(|regions| size_of::<Artifact<Regions>>() + Normalize::bytes(regions)).sum()
}

const DRAWN: &str = "Studio's areas in whole micrometres, for the views";

/// `Inside`, as it is drawn.
#[derive(Default, Hash)]
struct DrawnInside {
    fill: Artifact<Regions>,
    within: Artifact<Regions>,
}

#[derive(Hash)]
struct DrawInside;

impl Stage for DrawInside {
    type Input = Inside;
    type Output = DrawnInside;
    const NAME: &'static str = "Drawn insides";
    fn settings(&self) -> String {
        DRAWN.into()
    }
    fn run(&self, inside: &Inside) -> Result<DrawnInside> {
        Ok(DrawnInside { fill: areas(&inside.fill), within: areas(&inside.within) })
    }
    fn bytes(out: &DrawnInside) -> usize {
        drawn_bytes([&out.fill, &out.within])
    }
}

/// Where the top and the bottom of a layer are open.
#[derive(Default, Hash)]
struct DrawnMasks {
    top: Artifact<Regions>,
    bottom: Artifact<Regions>,
}

#[derive(Hash)]
struct DrawMasks;

impl Stage for DrawMasks {
    type Input = Surfaces;
    type Output = DrawnMasks;
    const NAME: &'static str = "Drawn masks";
    fn settings(&self) -> String {
        DRAWN.into()
    }
    fn run(&self, typed: &Surfaces) -> Result<DrawnMasks> {
        Ok(DrawnMasks {
            top: of_kinds(typed, &[Kind::Top]),
            bottom: of_kinds(typed, &[Kind::Bottom, Kind::BottomBridge]),
        })
    }
    fn bytes(out: &DrawnMasks) -> usize {
        drawn_bytes([&out.top, &out.bottom])
    }
}

/// The areas that infill, skins and bridges fill.
#[derive(Default, Hash)]
struct DrawnFills {
    top: Artifact<Regions>,
    bottom: Artifact<Regions>,
    sparse: Artifact<Regions>,
    over_infill: Artifact<Regions>,
    over_air: Artifact<Regions>,
}

#[derive(Hash)]
struct DrawFills;

impl Stage for DrawFills {
    type Input = Surfaces;
    type Output = DrawnFills;
    const NAME: &'static str = "Drawn fill areas";
    fn settings(&self) -> String {
        DRAWN.into()
    }
    fn run(&self, fill: &Surfaces) -> Result<DrawnFills> {
        Ok(DrawnFills {
            top: of_kinds(fill, &[Kind::Top]),
            bottom: of_kinds(fill, &[Kind::Bottom, Kind::BottomBridge]),
            sparse: of_kinds(fill, &[Kind::Internal]),
            over_infill: of_kinds(fill, &[Kind::InternalBridge]),
            over_air: of_kinds(fill, &[Kind::BottomBridge]),
        })
    }
    fn bytes(out: &DrawnFills) -> usize {
        drawn_bytes([&out.top, &out.bottom, &out.sparse, &out.over_infill, &out.over_air])
    }
}

/// What decides on the lifts of travels.
#[derive(Hash)]
struct DrawOverhangs;

impl Stage for DrawOverhangs {
    type Input = Overhangs;
    type Output = Regions;
    const NAME: &'static str = "Drawn overhangs";
    fn settings(&self) -> String {
        DRAWN.into()
    }
    fn run(&self, overhangs: &Overhangs) -> Result<Regions> {
        Ok(regions(overhangs.areas.iter()))
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

/// What an object has before its walls.
pub(crate) struct Source {
    pub id: mesh::ObjectId,
    pub name: String,
    pub strength: crate::Strength,
    pub overrides: crate::Overrides,
    pub cut: Port<crate::Cuts>,
    pub contours: LayerPort<crate::Contours>,
    pub slice_closing: Option<std::sync::Arc<crate::Node>>,
    pub regions: LayerPort<Regions>,
    pub footprint: LayerPort<Regions>,
    pub footprint_stage: std::sync::Arc<crate::Node>,
    pub layer_heights: super::StageView,
    pub bottom_repair: super::StageView,
}

/// The ports of an object for the rest of the plan and its inspection.
pub(crate) fn branch(
    source: Source,
    object: Object,
    strokes: &LayerPort<Strokes>,
    placement: &Port<Placement>,
    planning: &crate::Planning,
) -> (crate::Branch, crate::ObjectPaths) {
    let studio_stages = object.stages();
    // The rest of the plan also has the layers that Studio deletes.
    let paths = strokes
        .padded(&source.regions)
        .zip_shared(placement)
        .map(Project { nozzle: planning.job.firmware.tool_offset_um });
    let walls = paths.select("Printed walls", |p| &p.walls);
    let starts = paths.select("Wall starts", |p| &p.starts);
    let beads = paths.select("Overhang beads", |p| &p.beads);
    let gap_paths = paths.select("Gap paths", |p| &p.gaps);
    let top_skin = paths.select("Top skin", |p| &p.top);
    let bottom_skin = paths.select("Bottom skin", |p| &p.bottom);
    let solids = paths.select("Solid paths", |p| &p.solids);
    let sparse = paths.select("Sparse infill", |p| &p.sparse);
    let clips = paths.select("Sparse lines", |p| &p.clips);
    let internal = paths.select("Internal bridges", |p| &p.internal);
    let external = paths.select("External bridges", |p| &p.external);
    let order = paths.select("Printed order", |p| &p.order);
    let layer_paths = paths.derive("Layer paths", |p| crate::planning::LayerPaths {
        walls: p.walls.clone(),
        gaps: p.gaps.clone(),
        wall_cuts: None,
        wall_beads: p.beads.clone(),
        sparse: p.sparse.clone(),
        top: p.top.clone(),
        bottom: p.bottom.clone(),
        solids: p.solids.clone(),
        internal: p.internal.clone(),
        external: p.external.clone(),
    });
    let support = planning.support_check.map(|settings| {
        let checked = layer_paths.zip(&starts).derive("Opened walls", |(p, starts)| {
            crate::planning::LayerPaths { wall_cuts: Some(starts.clone()), ..(**p).clone() }
        });
        crate::SupportBranch::build(settings, &source.cut, &source.regions, &checked)
    });
    let inside = object.walls.inside.map(DrawInside).padded(&source.regions);
    let interior = inside.select("Fill area", |inside| &inside.fill);
    let raw_interior = inside.select("Within walls", |inside| &inside.within);
    let masks = object.surfaces.typed.map(DrawMasks).padded(&source.regions);
    let top_mask = masks.select("Top mask", |masks| &masks.top);
    let bottom_mask = masks.select("Bottom mask", |masks| &masks.bottom);
    let fill = object.surfaces.fill.map(DrawFills).padded(&source.regions);
    let top_area = fill.select("Top area", |fill| &fill.top);
    let bottom_area = fill.select("Bottom area", |fill| &fill.bottom);
    let sparse_area = fill.select("Sparse area", |fill| &fill.sparse);
    let internal_area = fill.select("Bridges over infill", |fill| &fill.over_infill);
    let external_area = fill.select("Bridges over air", |fill| &fill.over_air);
    let overhangs = crate::transfer::lifts_by_areas(planning).then_some(&object.overhangs);
    let hop_areas = overhangs.map(|areas| areas.map(DrawOverhangs).padded(&source.regions));
    let fill_areas = top_area.zip(&bottom_area).zip(&sparse_area).derive(
        "Fill areas",
        |(skins, sparse)| crate::FillAreas {
            internal: None,
            top: skins.0.clone(),
            bottom: skins.1.clone(),
            sparse: sparse.clone(),
        },
    );
    let perimeters = walls.zip(&interior).derive("Walls", |(walls, interior)| crate::Perimeters {
        last_pitch_um: 0,
        centres: Artifact::default(),
        walls: walls.clone(),
        wall_detail: Artifact::default(),
        interior: interior.clone(),
        residual: Artifact::default(),
    });
    let wall_starts = paths.derive("Wall starts", |p| WallStarts {
        loops: p.starts.clone(),
        limits: Artifact::default(),
        changed: true,
    });
    let rim = interior.context("No bridge rims", |_, _| Regions::default());
    let features = walls
        .all()
        .zip(&gap_paths.all())
        .zip(&clips.all().zip(&sparse.all()))
        .zip(&top_skin.all().zip(&bottom_skin.all()).zip(&solids.all()).zip(&internal.all().zip(&external.all())));
    let parts = crate::ObjectPaths {
        features,
        paths: layer_paths,
        walls: walls.clone(),
        runs: starts.all().zip(&beads.all()),
    };
    let within = perimeters.all().zip(&raw_interior.all());
    let masks = top_mask.all().zip(&bottom_mask.all());
    let mut shown = within
        .zip(&masks)
        .zip(&fill_areas.all().zip(&source.footprint.all()))
        .zip(&internal_area.all().zip(&external_area.all()))
        .zip(&order.all().zip(&wall_starts.all()))
        .derive("Shown areas", |_| ());
    if let Some(areas) = &hop_areas {
        shown = shown.zip(&areas.all()).derive("Shown areas", |_| ());
    }
    let branch = crate::Branch {
        id: source.id,
        name: source.name,
        strength: source.strength,
        overrides: source.overrides,
        cut: source.cut,
        contours: source.contours,
        slice_closing: source.slice_closing,
        islands: Some(object.islands.padded(&source.regions)),
        footprint: source.footprint,
        footprint_stage: source.footprint_stage,
        perimeters,
        top_walls: None,
        gap_fill: None,
        gap_paths,
        raw_walls: walls.clone(),
        wall_transitions: None,
        wall_contours: None,
        seam_contours: None,
        walls,
        wall_nesting: None,
        island_order: None,
        wall_bands: None,
        seams: None,
        wall_starts,
        wall_beads: Some(beads),
        raw_interior,
        classic_fill: None,
        interior,
        top_mask,
        bottom_mask,
        fill_areas,
        vertical_shell: None,
        surfaces: None,
        top_raster: None,
        solids: crate::SolidBranch {
            rims: None,
            rim,
            areas: None,
            sub_top: None,
            narrow: None,
            band_boundary: None,
            band_interior: None,
            bands: None,
            draft: None,
            paths: solids.clone(),
            seamed: solids.clone(),
            marked: solids,
            detect_floating: true,
        },
        bridges: None,
        top_area,
        bottom_area,
        sparse_area,
        direction: source.regions.context("Direction", |_, id| {
            if id.0.is_multiple_of(2) {
                crate::Direction::Horizontal
            } else {
                crate::Direction::Vertical
            }
        }),
        exposed_tops: None,
        top_skin,
        bottom_draft: None,
        bottom_skin,
        infill: clips,
        sparse_contours: None,
        sparse_walks: None,
        connected_infill: sparse,
        support,
        order,
        route_candidates: None,
        internal_regions: None,
        infill_crossings: None,
        infill_links: None,
        hop_stage: overhangs.map(|areas| areas.node.clone()),
        hop_areas,
        regions: source.regions,
        layer_heights: source.layer_heights,
        bottom_repair: Some(source.bottom_repair),
        studio_stages,
        studio_bridges: Some(crate::StudioBridges { internal_area, external_area, internal, external }),
        shown: Some(shown),
        strands: Some(paths.select("Extruded volumes", |p| &p.strands)),
    };
    (branch, parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipper6::{Point as Fine, Polyline};
    use studio::arcs::{Arc, Fit};

    #[test]
    fn arcs_that_end_where_they_start_give_nothing_to_their_neighbours() {
        let points = [[0, 0], [100_000, 0], [200_000, 0], [200_030, 0], [200_030, 100_000]];
        let points = points.map(|[x, y]| Fine { x, y }).to_vec();
        let arc = |start: usize, end: usize, length| Fit {
            start,
            end,
            arc: Some(Arc {
                center: Fine::default(),
                radius: 0.,
                length,
                angle: 0.,
                polar_start: 0.,
                polar_end: 0.,
                start: points[start],
                end: points[end],
                ccw: true,
            }),
        };
        let mut path =
            Path::new(Role::InternalInfill, Polyline { points: points.clone() }, 2., 0.45, 0.2);
        path.fitting = vec![arc(0, 2, 220_000.), arc(2, 3, 30.), arc(3, 4, 110_000.)];
        let stroke = Stroke { part: Part::Infill, paths: vec![path], loop_length: None };
        let grid = Grid { origin: [0.; 2], nozzle: [0.; 2], offset: [0; 2] };
        let printed = edges(&stroke, &grid, &mut None);
        let volumes: Vec<_> = printed.iter().map(|e| (e.to, (e.volume * 1e9).round())).collect();
        assert_eq!(volumes, [([1000, 0], 2.2e9), ([2000, 0], 2.2e9), ([2000, 1000], 2.2e9)]);
    }

    #[test]
    fn strokes_start_where_the_arc_before_them_ended() {
        let grid = Grid { origin: [0.; 2], nozzle: [0.; 2], offset: [0; 2] };
        let stroke = |points: [[i32; 2]; 2], end: Option<[i32; 2]>| {
            let fine = |[x, y]: [i32; 2]| Fine { x, y };
            let points = points.map(fine).to_vec();
            let mut path =
                Path::new(Role::ExternalPerimeter, Polyline { points: points.clone() }, 2., 0.45, 0.2);
            let arc = end.map(|end| Arc {
                center: Fine::default(),
                radius: 0.,
                length: 110_000.,
                angle: 0.,
                polar_start: 0.,
                polar_end: 0.,
                start: points[0],
                end: fine(end),
                ccw: true,
            });
            path.fitting = vec![Fit { start: 0, end: 1, arc }];
            Stroke { part: Part::Infill, paths: vec![path], loop_length: None }
        };
        // The end of an arc may be a unit away from the last of its points.
        let first = stroke([[0, 0], [100_050, 0]], Some([100_049, 0]));
        let second = stroke([[100_050, 0], [200_000, 0]], None);
        let mut end = None;
        assert_eq!(points(&edges(&first, &grid, &mut end)), [[0, 0], [1000, 0]]);
        assert_eq!(points(&edges(&second, &grid, &mut end)), [[1000, 0], [2000, 0]]);
        assert_eq!(points(&edges(&second, &grid, &mut None)), [[1001, 0], [2000, 0]]);
    }

    /// Studio's smoothing of the speed can leave a path without length away from its place.
    #[test]
    fn strands_say_where_the_nozzle_jumps() {
        use Start::{Jump, On, Stroke as First};
        let grid = Grid { origin: [0.; 2], nozzle: [0.; 2], offset: [0; 2] };
        let around = |paths: &[&[[i32; 2]]]| {
            let path = |points: &&[[i32; 2]]| {
                let points = points.iter().map(|&[x, y]| Fine { x, y }).collect();
                Path::new(Role::ExternalPerimeter, Polyline { points }, 2., 0.45, 0.2)
            };
            let paths = paths.iter().map(path).collect();
            let mut out = Sorter::default();
            out.stroke(&Stroke { part: Part::Wall, paths, loop_length: Some(4.) }, &grid);
            let edges: Vec<_> = out.starts.iter().map(|start| start.segments).collect();
            (out.strands.iter().map(|strand| strand.start).collect::<Vec<_>>(), edges)
        };
        let [a, b, c, d] = [[0, 0], [100_000, 0], [100_000, 100_000], [0, 100_000]];
        let whole = |starts: [Start; 4]| (starts.to_vec(), vec![4]);
        assert_eq!(around(&[&[a, b], &[b, c], &[c, d, a]]), whole([First, On, On, On]));
        // One in its place takes the nozzle nowhere.
        assert_eq!(around(&[&[a, b], &[b, b], &[b, c, d, a]]), whole([First, On, On, On]));
        assert_eq!(around(&[&[a, b, c], &[b, b], &[c, d, a]]), whole([First, On, Jump, On]));
        // Studio's points are finer than the plan's.
        assert_eq!(around(&[&[a, b, c], &[[100_030, 100_000], d, a]]), whole([First, On, Jump, On]));
        // Before the loop there is always a way.
        assert_eq!(around(&[&[c, c], &[a, b, c, d, a]]), whole([First, On, On, On]));
        assert_eq!(around(&[&[a, b], &[c, d, a]]), (vec![First, Jump, On], vec![1, 2]));
    }
}

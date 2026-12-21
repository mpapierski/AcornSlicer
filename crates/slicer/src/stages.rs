use crate::{
    Density, Heights,
    geometry::{self, Point, Ring, Segment},
};
use mesh::Mesh;
use pipeline::{Artifact, LayerSchedule, LayerStack, Result, Stage};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub const LINE_WIDTH_UM: i64 = 450;
pub(crate) const SECTION_SCALE: std::num::NonZeroU32 =
    std::num::NonZeroU32::new((1000 * geometry::FinePolygons::UNITS_PER_UM) as u32).unwrap();
pub struct Source {
    pub mesh: Arc<Mesh>,
    pub bounds: Option<mesh::Aabb>,
}
impl Source {
    pub fn new(mesh: Arc<Mesh>) -> Self {
        Self { bounds: mesh.bounds(), mesh }
    }
}
impl Hash for Source {
    fn hash<H: Hasher>(&self, h: &mut H) {
        for p in &self.mesh.positions {
            p.map(|v| if v == 0. { 0 } else { v.to_bits() }).hash(h)
        }
    }
}

#[derive(Hash)]
pub struct Contour {
    pub points: Vec<Point>,
    pub closed: bool,
}
pub type Contours = Vec<Contour>;

/// Closed cuts only. Retain the fraction lost by the public µm projection
/// without copying another set of 64-bit XY coordinates into the cache.
/// Two distinct intersections can occupy one µm cell, including the seam.
#[derive(Hash)]
struct CutOffset {
    fraction: [i32; 2],
    repeated: bool,
}

impl CutOffset {
    const SCALE: i64 = geometry::FinePolygons::UNITS_PER_UM;

    #[cfg(test)]
    fn fine(raw: [f32; 2]) -> Point {
        raw.map(|v| (f64::from(v) * (1000 * Self::SCALE) as f64).round() as i64)
    }

    #[cfg(test)]
    fn new(raw: [f32; 2], point: Point, repeated: bool) -> Self {
        Self::from_grid(Self::fine(raw), point, repeated).unwrap()
    }

    fn from_grid(grid: Point, point: Point, repeated: bool) -> Result<Self> {
        // The two projections round at different times. Their difference
        // can exceed half a micron for large mesh coordinates.
        let delta = |i: usize| {
            i32::try_from(grid[i] - point[i] * Self::SCALE)
                .map_err(|_| "Mesh exceeds the polygon coordinate range")
        };
        Ok(Self {
            fraction: [delta(0)?, delta(1)?],
            repeated,
        })
    }

    fn restore(&self, point: Point) -> Point {
        std::array::from_fn(|i| point[i] * Self::SCALE + i64::from(self.fraction[i]))
    }
}

/// A vertex discarded by the mesh simplifier may become a corner after
/// rounding to the 10 nm grid. Keep only the points that survive on this
/// grid so flat faceted walls still share one layer key.
#[derive(Hash, Default)]
struct CutRing {
    offsets: Vec<CutOffset>,
    omitted: Vec<(usize, Point)>,
}

impl CutRing {
    fn new(points: &mut Ring, omitted: Vec<mesh::OmittedPoint>) -> Result<Self> {
        // Compact kept intersections in place. Omitted points refer to
        // the next retained vertex in this same (possibly reversed) loop.
        if points
            .iter()
            .flatten()
            .any(|v| v.unsigned_abs() > 100_000_000 * 1000 * CutOffset::SCALE as u64)
        {
            return Err("Mesh exceeds the polygon coordinate range".into());
        }
        let mut removed = Vec::with_capacity(omitted.len());
        let mut cursor = 0;
        for (i, vertex) in omitted.iter().enumerate() {
            if vertex.point.iter().any(|v| !v.is_finite() || v.abs() > 1e8) {
                return Err("Mesh exceeds the polygon coordinate range".into());
            }
            let at = vertex.before + i;
            points.copy_within(cursor..at, cursor - i);
            removed.push((vertex.before, points[at]));
            cursor = at + 1;
        }
        points.copy_within(cursor.., cursor - omitted.len());
        points.truncate(points.len() - omitted.len());
        let n = points.len();
        removed.retain(|&(before, p)| {
            let a = points[(before + n - 1) % n];
            let b = points[before % n];
            geometry::cross(a, b, p) != 0
                || (0..2).any(|i| p[i] < a[i].min(b[i]) || p[i] > a[i].max(b[i]))
        });
        removed.shrink_to_fit();
        Ok(Self {
            offsets: Vec::with_capacity(n),
            omitted: removed,
        })
    }

    fn restore(&self, contour: &Contour) -> Ring {
        // A final point removed by closure refers back to the first.
        let mut points = contour.points.iter().cycle();
        let mut point = contour.points[0];
        let mut omitted = self.omitted.iter().peekable();
        let mut ring = Vec::with_capacity(self.offsets.len() + self.omitted.len());
        for (i, offset) in self.offsets.iter().enumerate() {
            while let Some(&(_, p)) = omitted.next_if(|(before, _)| *before == i) {
                ring.push(p);
            }
            if !offset.repeated {
                point = *points.next().unwrap();
            }
            ring.push(offset.restore(point));
        }
        ring.extend(omitted.map(|&(_, p)| p));
        ring
    }

    fn bytes(&self) -> usize {
        self.offsets.capacity() * size_of::<CutOffset>()
            + self.omitted.capacity() * size_of::<(usize, Point)>()
    }
}

#[derive(Hash, Default)]
pub(crate) struct CutDetails(Vec<CutRing>);

impl CutDetails {
    fn rings(&self, contours: &Contours) -> Vec<Ring> {
        contours
            .iter()
            .filter(|c| c.closed)
            .zip(&self.0)
            .map(|(contour, detail)| detail.restore(contour))
            .collect()
    }

    fn bytes(&self) -> usize {
        self.0.capacity() * size_of::<CutRing>() + self.0.iter().map(CutRing::bytes).sum::<usize>()
    }
}

#[derive(Hash)]
pub struct Cuts {
    source_bounds: [[u32; 3]; 2],
    pub mesh: Artifact<mesh::MeshAudit>,
    pub layers: LayerStack<Contours>,
    pub(crate) detail: LayerStack<CutDetails>,
    pub open: usize,
    pub truncated: bool,
}
impl Cuts {
    /// Retain the bounds used to cut this exact mesh. Export checks can
    /// compare the placement metadata without visiting the vertices again.
    pub fn source_bounds(&self) -> mesh::Aabb {
        let [min, max] = self.source_bounds.map(|p| p.map(f32::from_bits));
        mesh::Aabb::new(min, max)
    }
}
pub type Regions = Vec<Ring>;
#[derive(Clone, Hash)]
pub struct Wall {
    pub width_um: i64,
    pub depth: u8,
    pub points: Ring,
}
#[derive(Clone, Hash)]
pub struct WallPaths {
    pub loops: Vec<Wall>,
}
/// One uniform-width, continuous skin stroke. Runs partition the edge array
/// in traversal order, so the preview and the emitter consume the same edges.
#[derive(Hash)]
pub struct SkinRun {
    /// Connected strokes in this monotonic pass keep their relative order.
    pub pass: usize,
    pub end: usize,
    pub width_um: i64,
}
#[derive(Hash)]
pub struct InfillPaths {
    /// Empty for unconnected clips, where each segment is a separate stroke.
    pub runs: Vec<SkinRun>,
    pub width_um: i64,
    pub segments: Vec<Segment>,
}
impl InfillPaths {
    pub fn run(&self, index: usize) -> (&[Segment], i64) {
        if self.runs.is_empty() {
            return (std::slice::from_ref(&self.segments[index]), self.width_um);
        }
        let start = if index == 0 {
            0
        } else {
            self.runs[index - 1].end
        };
        let run = &self.runs[index];
        (&self.segments[start..run.end], run.width_um)
    }
    pub fn edges(&self) -> impl Iterator<Item = (Segment, i64)> + '_ {
        let mut group = 0;
        self.segments.iter().enumerate().map(move |(i, &s)| {
            if self.runs.get(group).is_some_and(|r| r.end == i) {
                group += 1;
            }
            (
                s,
                self.runs.get(group).map_or(self.width_um, |r| r.width_um),
            )
        })
    }
    pub(crate) fn stroke(&self, index: usize) -> (&[Point], i64) {
        (&self.segments[index], self.width_um)
    }
}
#[derive(Hash)]
pub struct Perimeters {
    pub(crate) last_pitch_um: i64,
    /// Unrounded counterpart of the last centres, used by Classic offsets.
    pub(crate) centres: Artifact<geometry::FineRegions>,
    pub walls: Artifact<WallPaths>,
    pub(crate) wall_detail: Artifact<crate::classic::WallDetail>,
    /// In Studio mode the last wall centres are retained until gap coverage is known.
    pub interior: Artifact<Regions>,
    pub(crate) residual: Artifact<crate::classic::Residual>,
}

fn ring_bytes(r: &Ring) -> usize {
    r.capacity() * size_of::<Point>()
}

/// Choose the origin of the micrometre grid used to project fine cuts.
/// Both variants keep the slice independent of the instance position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SectionXY {
    #[default]
    Direct,
    Centered,
}

/// How to transform vertex heights before intersecting the layer planes.
/// The tie policy is a separate choice, applied after this transform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SectionZ {
    #[default]
    Direct,
    Centered,
}

#[derive(Hash)]
pub struct Cut {
    pub side: mesh::PlaneSide,
    pub section_z: SectionZ,
    pub heights: Heights,
    pub z_bits: u32,
}
impl Stage for Cut {
    type Input = Source;
    type Output = Cuts;
    const NAME: &'static str = "Contours";
    const VERSION: u32 = 9;
    fn settings(&self) -> String {
        format!(
            "{:.2} mm · first {:.2} mm · {:?} Z · {:?} at ties · mesh-centred 10 nm detail",
            self.heights.normal_um as f32 / 1000.,
            self.heights.first_um as f32 / 1000.,
            self.section_z,
            self.side
        )
    }
    fn run(&self, source: &Source) -> Result<Cuts> {
        let z = f32::from_bits(self.z_bits);
        let mesh = &source.mesh;
        let bounds = source.bounds.ok_or("Empty mesh")?;
        let height = bounds.max[2] + z;
        let spans = self.heights.settings().layers(height);
        let truncated = !height.is_finite() || spans.last().is_some_and(|s| s.top < height - 1e-6);
        // Studio v02.09.02.62, PrintObjectSlice.cpp::new_layers. Round the
        // midpoint once when handing it to the mesh slicer. Averaging two
        // f32 layer boundaries can put a coplanar face on the wrong side
        // before the configured vertex tie policy even sees it.
        let top = |i: usize| {
            u64::from(self.heights.first_um) + i as u64 * u64::from(self.heights.normal_um)
        };
        let planes: Vec<_> = (0..spans.len())
            .map(|i| {
                let bottom = i.checked_sub(1).map_or(0, top);
                ((bottom + top(i)) as f64 / 2000.) as f32
            })
            .collect();
        let mut open = 0;
        let mut layers = Vec::with_capacity(spans.len());
        let mut detail = Vec::with_capacity(spans.len());
        // Keep the plate's Z registration, but all paths use object-local XY.
        // Bambu Studio v02.09.02.62, ModelVolume::center_geometry_after_creation
        // and TriangleMeshSlicer::transform_mesh_vertices_for_slicing. A
        // float endpoint is centred before scaling. Even a one-unit change
        // here can change a later Douglas–Peucker split at the shell edge.
        let mesh::GridSections { sections, rings } = mesh::slice_mesh_in_frame(
            &mesh.positions,
            [0., 0., z],
            &planes,
            self.side,
            SECTION_SCALE,
            mesh::GridOrigin::Centered(bounds),
            (self.section_z == SectionZ::Centered).then(|| bounds.center()[2]),
        );
        let audit = sections.audit;
        for ((cuts, extras), grid) in sections.layers.into_iter().zip(sections.omitted).zip(rings) {
            let mut contours = Vec::new();
            let mut offsets = CutDetails::default();
            for ((c, omitted), mut grid) in cuts.into_iter().zip(extras).zip(grid) {
                if c.points
                    .iter()
                    .flatten()
                    .any(|v| !v.is_finite() || v.abs() > 1e8)
                {
                    return Err("Mesh exceeds the polygon coordinate range".into());
                }
                let mut points = Vec::with_capacity(c.points.len());
                let mut ring = if c.closed {
                    CutRing::new(&mut grid, omitted)?
                } else {
                    CutRing::default()
                };
                for (i, p) in c.points.into_iter().enumerate() {
                    let point = p.map(|v| (f64::from(v) * 1000.).round() as i64);
                    let repeated = points.last() == Some(&point);
                    if c.closed {
                        ring.offsets
                            .push(CutOffset::from_grid(grid[i], point, repeated)?);
                    }
                    if !repeated {
                        points.push(point);
                    }
                }
                if c.closed && points.len() > 1 && points.first() == points.last() {
                    points.pop();
                }
                if points.len() < 2 {
                    continue;
                }
                let closed = c.closed && points.len() >= 3;
                if closed {
                    offsets.0.push(ring);
                } else {
                    open += 1;
                }
                contours.push(Contour { points, closed });
            }
            layers.push(contours);
            detail.push(Artifact::new(offsets));
        }
        while layers.last().is_some_and(Vec::is_empty) {
            layers.pop();
            detail.pop();
        }
        let tops = (0..layers.len()).map(top).collect();
        let schedule = LayerSchedule::new(tops)?;
        Ok(Cuts {
            source_bounds: [bounds.min, bounds.max].map(|p| p.map(f32::to_bits)),
            mesh: Artifact::new(audit),
            detail: LayerStack::new(schedule.clone(), detail)?,
            layers: LayerStack::new(schedule, layers.into_iter().map(Artifact::new).collect())?,
            open,
            truncated,
        })
    }
    fn bytes(o: &Cuts) -> usize {
        o.layers
            .iter()
            .zip(o.detail.iter())
            .map(|(layer, detail)| {
                size_of::<u64>()
                    + size_of::<Artifact<CutDetails>>()
                    + size_of::<CutDetails>()
                    + detail.bytes()
                    + size_of::<Artifact<Contours>>()
                    + size_of::<Contours>()
                    + layer.capacity() * size_of::<Contour>()
                    + layer.iter().map(|c| ring_bytes(&c.points)).sum::<usize>()
            })
            .sum()
    }
}

/// The native XY origin in section ticks. Use the complete translation
/// because rounding a half-micrometre tie depends on its sign. Return it
/// to the instance transform before rounding the placement once.
#[derive(Clone, Copy, Default, Hash)]
pub(crate) struct SectionFrame(Point);

impl SectionFrame {
    const SCALE: i64 = geometry::FinePolygons::UNITS_PER_UM;

    pub(crate) fn centered(section: Point) -> Self {
        Self(section)
    }

    pub(crate) fn local(self, p: Point) -> Point {
        [p[0] - self.0[0], p[1] - self.0[1]]
    }

    pub(crate) fn source_mm(self, xy: [f32; 2]) -> [f64; 2] {
        std::array::from_fn(|i| f64::from(xy[i]) + self.0[i] as f64 / (1000 * Self::SCALE) as f64)
    }

    pub(crate) fn placement(self, xy: [f32; 2]) -> Point {
        std::array::from_fn(|i| {
            (f64::from(xy[i]) * 1000. + self.0[i] as f64 / Self::SCALE as f64).round() as i64
        })
    }
}

#[derive(Hash)]
pub(crate) struct CloseCuts {
    pub radius_um: u32,
    pub frame: SectionFrame,
}
impl Stage for CloseCuts {
    type Input = (Artifact<Contours>, Artifact<CutDetails>);
    type Output = geometry::FineRegions;
    const NAME: &'static str = "Slice closing";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        format!(
            "Positive winding · {} µm radius · 10 nm grid · simplify at 2.5 µm · centre offset {:?} ticks",
            self.radius_um, self.frame.0
        )
    }
    fn run(&self, (contours, detail): &Self::Input) -> Result<Self::Output> {
        let mut cuts = detail.rings(contours);
        for p in cuts.iter_mut().flatten() {
            *p = self.frame.local(*p);
        }
        Ok(geometry::FinePolygons::close_cuts(&cuts, self.radius_um)?.grid())
    }
    fn bytes(r: &Self::Output) -> usize {
        r.bytes()
    }
}

/// Keep sub-µm changes out of downstream cache keys when a consumer only
/// needs the public outline.
#[derive(Hash)]
pub(crate) struct Quantize;
impl Stage for Quantize {
    type Input = geometry::FineRegions;
    type Output = Regions;
    const NAME: &'static str = "Regions";
    fn settings(&self) -> String {
        "Canonical material at 1 µm".into()
    }
    fn run(&self, fine: &Self::Input) -> Result<Regions> {
        fine.polygons().into_regions()
    }
    fn bytes(r: &Regions) -> usize {
        Normalize::bytes(r)
    }
}

#[derive(Hash)]
pub struct Normalize {
    pub closing_radius_um: u32,
}
impl Stage for Normalize {
    type Input = Contours;
    type Output = Regions;
    const NAME: &'static str = "Regions";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        format!(
            "Positive winding · {} µm gap closing radius",
            self.closing_radius_um
        )
    }
    fn run(&self, c: &Contours) -> Result<Regions> {
        let rings: Vec<_> = c.iter().filter(|c| c.closed).map(|c| c.points.clone()).collect();
        let material = geometry::normalize(&rings)?;
        geometry::close_slices(material, i64::from(self.closing_radius_um))
    }
    fn bytes(r: &Regions) -> usize {
        r.capacity() * size_of::<Ring>() + r.iter().map(ring_bytes).sum::<usize>()
    }
}

#[derive(Hash)]
pub struct Classic {
    pub count: u8,
    pub outer: crate::bead::Line,
    pub inner: crate::bead::Line,
    pub studio: Option<crate::classic::OffsetSettings>,
}
impl Stage for Classic {
    type Input = (Artifact<Regions>, Artifact<geometry::FineRegions>);
    type Output = Perimeters;
    const NAME: &'static str = "Walls";
    const VERSION: u32 = 9;
    fn settings(&self) -> String {
        if self.count == 0 {
            return "No walls".into();
        }
        if let Some(s) = self.studio {
            let inner = if self.count > 1 {
                format!(" · inner {}", self.inner)
            } else {
                String::new()
            };
            return format!(
                "Classic · {} walls · outer {}{inner} · {}",
                self.count,
                self.outer,
                if s.thin_nozzle_um.is_some() {
                    "detect thin walls"
                } else {
                    "narrow loops"
                }
            );
        }
        if self.count == 1 {
            return format!("1 wall · {}", self.outer);
        }
        format!(
            "{} walls · outer {} · inner {}",
            self.count, self.outer, self.inner
        )
    }
    fn run(&self, (layer, detail): &Self::Input) -> Result<Perimeters> {
        let layer = &**layer;
        if let Some(s) = self.studio {
            return crate::classic::perimeters(self, s, layer, detail);
        }
        let mut walls = vec![];
        let interior = if self.count == 0 || layer.is_empty() {
            layer.clone()
        } else {
            let mut offsets = geometry::Insets::new(layer);
            // Keep the outside edge on the contour. Subsequent centres use
            // half the pitch of each adjacent bead, in half-micrometre units.
            let mut inset2 = self.outer.width_um - self.outer.pitch_um;
            for depth in 0..self.count {
                let line = if depth == 0 { self.outer } else { self.inner };
                line.validate()?;
                let distance = (inset2 + line.pitch_um) / 2;
                inset2 += 2 * line.pitch_um;
                let loops = offsets.at(distance)?;
                if loops.is_empty() {
                    break;
                }
                walls.extend(loops.into_iter().map(|points| Wall {
                    depth,
                    points,
                    width_um: line.width_um,
                }));
            }
            offsets.at((inset2 + 1) / 2)?
        };
        Ok(Perimeters {
            centres: Artifact::default(),
            wall_detail: Artifact::default(),
            last_pitch_um: if self.count > 1 {
                self.inner.pitch_um
            } else {
                self.outer.pitch_um
            },
            walls: Artifact::new(WallPaths { loops: walls }),
            interior: Artifact::new(interior),
            residual: Artifact::new(Default::default()),
        })
    }
    fn bytes(p: &Perimeters) -> usize {
        size_of::<Perimeters>()
            + path_bytes(&p.walls)
            + Normalize::bytes(&p.interior)
            + p.residual.bytes()
            + p.centres.bytes()
            + p.wall_detail.bytes()
    }
}

#[derive(Hash, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Horizontal,
    Vertical,
}

#[derive(Hash, Clone, Copy)]
pub struct Rectilinear {
    pub density: Density,
    pub line: crate::bead::Line,
    pub step_nm: i64,
}
impl Rectilinear {
    pub fn new(density: Density, line: crate::bead::Line, pitch_um: f64) -> Self {
        // Studio casts the scanline spacing to coord_t at 10 nm resolution
        // before multiplying by the row index. Early µm rounding drifts.
        let fraction = f64::from(f32::from(density.percent()) / 100.);
        let step_nm = if fraction == 0. {
            0
        } else {
            (pitch_um * 100. / fraction) as i64 * 10
        };
        Self { density, line, step_nm }
    }
}

impl Stage for Rectilinear {
    type Input = (Artifact<Regions>, Artifact<(Direction, i64)>);
    type Output = InfillPaths;
    const NAME: &'static str = "Infill";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!("{}% · 0° / 90° · {}", self.density.percent(), self.line)
    }
    fn run(&self, (area, direction): &Self::Input) -> Result<InfillPaths> {
        let segments = geometry::lines(
            area,
            direction.0 == Direction::Vertical,
            self.line,
            geometry::Pattern::Sparse {
                center_nm: direction.1,
                step_nm: self.step_nm,
                full: self.density.percent() == 100,
            },
        )?;
        Ok(InfillPaths {
            runs: Vec::new(),
            width_um: self.line.width_um,
            segments,
        })
    }
    fn bytes(p: &InfillPaths) -> usize {
        size_of::<InfillPaths>()
            + p.runs.capacity() * size_of::<SkinRun>()
            + p.segments.capacity() * size_of::<Segment>()
    }
}

pub fn path_bytes(p: &WallPaths) -> usize {
    size_of::<WallPaths>()
        + p.loops.capacity() * size_of::<Wall>()
        + p.loops.iter().map(|w| ring_bytes(&w.points)).sum::<usize>()
}

#[cfg(test)]
mod cut_tests {
    use super::*;

    #[test]
    fn fine_cut_restores_the_original_frame_of_an_off_centre_mesh() {
        let mesh = Mesh::cuboid([8192.25, -16384.125, 0.], [8194.25, -16383.125, 0.2]);
        let cuts = Cut {
            side: mesh::PlaneSide::default(),
            section_z: SectionZ::default(),
            heights: mesh::SliceSettings::default().into(),
            z_bits: 0_f32.to_bits(),
        }
        .run(&Source::new(Arc::new(mesh)))
        .unwrap();
        let rings = cuts.detail[0].rings(&cuts.layers[0]);
        assert_eq!(rings.len(), 1);
        // Scaling before centring loses several 10 nm units here.
        for x in [819_225_000, 819_425_000] {
            for y in [-1_638_412_500, -1_638_312_500] {
                assert!(rings[0].contains(&[x, y]));
                assert!(cuts.layers[0][0].points.contains(&[x / 100, y / 100]));
            }
        }
    }

    #[test]
    fn closing_distinguishes_slots_that_round_to_the_same_contour() {
        let slots = |gap: f32| {
            let mut mesh = Mesh::cuboid([0.; 3], [2., 4., 0.2]);
            let bar = Mesh::cuboid([2. + gap, 0., 0.], [4., 4., 0.2]);
            mesh.positions.extend(bar.positions);
            mesh.normals.extend(bar.normals);
            Cut {
                side: mesh::PlaneSide::default(),
                section_z: SectionZ::default(),
                heights: mesh::SliceSettings::default().into(),
                z_bits: 0_f32.to_bits(),
            }
            .run(&Source::new(Arc::new(mesh)))
            .unwrap()
        };
        let narrow = slots(0.0977);
        let wide = slots(0.0983);
        assert_eq!(narrow.layers[0].fingerprint(), wide.layers[0].fingerprint());
        assert_ne!(narrow.detail[0].fingerprint(), wide.detail[0].fingerprint());
        let close = |cuts: &Cuts| {
            let input = (cuts.layers[0].clone(), cuts.detail[0].clone());
            let fine = CloseCuts {
                radius_um: 49,
                frame: SectionFrame::default(),
            }
            .run(&input)
            .unwrap();
            Quantize.run(&fine).unwrap()
        };
        assert_eq!(close(&narrow).len(), 1);
        assert_eq!(close(&wide).len(), 2);
    }

    #[test]
    fn detail_restores_a_grid_corner_without_splitting_flat_edges() {
        // The middle vertex misses the segment by 0.3 nm before rounding.
        // On the 10 nm working grid it becomes a distinct corner.
        let points = [[0., 0.], [1., 0.000010], [1., 1.]];
        let omitted = vec![
            mesh::OmittedPoint {
                before: 1,
                point: [0.49, 0.0000052],
            },
            mesh::OmittedPoint {
                before: 2,
                point: [1., 0.5],
            },
        ];
        let contour = Contour {
            points: vec![[0, 0], [1000, 0], [1000, 1000]],
            closed: true,
        };
        let mut grid = points.map(CutOffset::fine).to_vec();
        for (i, o) in omitted.iter().enumerate() {
            grid.insert(o.before + i, CutOffset::fine(o.point));
        }
        let mut ring = CutRing::new(&mut grid, omitted).unwrap();
        assert_eq!(grid, points.map(CutOffset::fine));
        for (point, &coarse) in points.into_iter().zip(&contour.points) {
            ring.offsets.push(CutOffset::new(point, coarse, false));
        }
        assert_eq!(
            ring.restore(&contour),
            vec![[0, 0], [49000, 1], [100000, 1], [100000, 100000]]
        );

        // A cuboid still has a single reusable closure input across heights.
        let source = Source::new(Arc::new(Mesh::cuboid([0.; 3], [8., 4., 1.])));
        let cuts = Cut {
            side: mesh::PlaneSide::default(),
            section_z: SectionZ::default(),
            heights: mesh::SliceSettings::default().into(),
            z_bits: 0_f32.to_bits(),
        }
        .run(&source)
        .unwrap();
        assert_eq!(cuts.layers.len(), 5);
        assert!(
            cuts.layers
                .iter()
                .all(|layer| layer.fingerprint() == cuts.layers[0].fingerprint())
        );
        assert!(
            cuts.detail
                .iter()
                .all(|layer| layer.fingerprint() == cuts.detail[0].fingerprint())
        );
    }

    #[test]
    fn nearby_cut_vertices_survive_both_coarse_deduplication_and_closure() {
        let points = vec![[0, 0], [1000, 0], [1000, 1000]];
        let offsets = CutDetails(vec![CutRing {
            offsets: vec![
                CutOffset::new([0., 0.], points[0], false),
                CutOffset::new([0.0004, -0.0004], points[0], true),
                CutOffset::new([1., 0.], points[1], false),
                CutOffset::new([1., 1.], points[2], false),
                CutOffset::new([-0.0003, 0.0002], points[0], false),
            ],
            omitted: Vec::new(),
        }]);
        let contours = vec![Contour {
            points,
            closed: true,
        }];
        assert_eq!(
            offsets.rings(&contours),
            vec![vec![
                [0, 0],
                [40, -40],
                [100000, 0],
                [100000, 100000],
                [-30, 20]
            ]]
        );
    }
}

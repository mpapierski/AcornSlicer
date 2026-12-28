use crate::native::{Facts, Results, Run, Show, StageResult};
use crate::{
    Density, Heights,
    geometry::{self, Point, Ring, Segment},
};
use mesh::studio::LayerHeights;
use mesh::{Mesh, SliceSettings};
use pipeline::{Artifact, Fingerprint, LayerId, LayerSchedule, LayerStack, Port, Result, Stage};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub const LINE_WIDTH_UM: i64 = 450;
pub(crate) const SECTION_SCALE: std::num::NonZeroU32 =
    std::num::NonZeroU32::new((1000 * geometry::FinePolygons::UNITS_PER_UM) as u32).unwrap();
const _: () = assert!(SECTION_SCALE.get() == mesh::UNITS_PER_MM.get());
pub struct Source {
    pub mesh: Arc<Mesh>,
    pub bounds: Option<mesh::Aabb>,
}
impl Source {
    pub fn new(mesh: Arc<Mesh>) -> Self {
        let bounds = mesh.bounds().map(|mesh::Aabb { min, max }| {
            // There is one zero, as in the hash.
            let [min, max] = [min, max].map(|corner| corner.map(|v| v + 0.));
            mesh::Aabb { min, max }
        });
        Self { bounds, mesh }
    }
}
impl Hash for Source {
    fn hash<H: Hasher>(&self, h: &mut H) {
        // The bounds are those of the mesh.
        let Self { mesh, bounds: _ } = self;
        for p in &mesh.positions {
            p.map(|v| if v == 0. { 0 } else { v.to_bits() }).hash(h)
        }
        // The repaired connectivity of a file selects its loops.
        let surface = mesh.imported();
        surface.map(|surface| &surface.triangles).hash(h);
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

/// One of Studio's slice loops. The µm contour leaves out points that are
/// corners on the 10 nm grid, and all points of a loop too small for it.
/// Without `offsets` the loop has no contour.
#[derive(Hash, Default)]
struct CutRing {
    offsets: Vec<CutOffset>,
    omitted: Vec<(usize, Point)>,
}

impl CutRing {
    /// Split the exact loop into the points of its contour, which stay in
    /// `points`, and the omitted ones.
    fn new(points: &mut Ring, omitted: Vec<mesh::OmittedPoint>) -> Self {
        // Omitted points refer to the next retained vertex.
        let n = points.len();
        let mut removed = Vec::with_capacity(omitted.len());
        let mut kept = Vec::with_capacity(n - omitted.len());
        let mut omitted = omitted.iter().peekable();
        for (i, &p) in points.iter().enumerate() {
            if omitted.next_if(|o| o.before == kept.len()).is_none() {
                kept.push(p);
                continue;
            }
            // Clipper 6 AddPath removes a point strictly inside the segment
            // between its neighbours, so the union cannot tell. On a flat
            // wall its place depends on the height, which would split the
            // layer key.
            let (a, b) = (points[(i + n - 1) % n], points[(i + 1) % n]);
            let inside = geometry::cross(a, b, p) == 0
                && (0..2).all(|k| (a[k].min(b[k])..=a[k].max(b[k])).contains(&p[k]));
            if !inside || p == a || p == b {
                removed.push((kept.len(), p));
            }
        }
        removed.shrink_to_fit();
        *points = kept;
        Self {
            offsets: Vec::with_capacity(points.len()),
            omitted: removed,
        }
    }

    /// A loop that has no contour of its own.
    fn hidden(points: Ring) -> Self {
        Self {
            offsets: Vec::new(),
            omitted: points.into_iter().map(|p| (0, p)).collect(),
        }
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
    /// Studio's loops before the union, in ticks of the mesh's own XY. Only
    /// points strictly inside a straight edge are missing.
    pub(crate) fn rings(&self, contours: &Contours) -> Vec<Ring> {
        let mut contours = contours.iter().filter(|c| c.closed);
        let restore = |detail: &CutRing| {
            if detail.offsets.is_empty() {
                return Some(detail.omitted.iter().map(|&(_, p)| p).collect());
            }
            contours.next().map(|c| detail.restore(c))
        };
        self.0.iter().filter_map(restore).collect()
    }

    /// Whether rings without a contour enclose something. A ridge at the height of the cut goes there
    /// and back on the same line.
    fn has_area(&self) -> bool {
        let point = |[x, y]: Point| Some(clipper6::Point { x: x.try_into().ok()?, y: y.try_into().ok()? });
        let ring = |ring: Ring| Some(clipper6::Polygon { points: ring.into_iter().map(point).collect::<Option<_>>()? });
        let rings: Option<Vec<_>> = self.rings(&Contours::new()).into_iter().map(ring).collect();
        // The closing refuses those that are too far away.
        rings.is_none_or(|rings| !clipper6::union_ex_fill(&rings, clipper6::PolyFillType::NonZero).is_empty())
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
        // Areas of one layer may have lines of their own width.
        let run = self.runs.partition_point(|run| run.end <= index);
        (&self.segments[index], self.runs.get(run).map_or(self.width_um, |run| run.width_um))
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

/// Where layers of an object end above the bed, in millimetres. All bits are those of Studio.
#[derive(Clone, Debug, Default)]
pub struct Tops {
    pub print_z: Vec<f64>,
    /// The object is higher than all layers that we make.
    pub truncated: bool,
}

impl Hash for Tops {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { print_z, truncated } = self;
        (truncated, print_z.len()).hash(h);
        print_z.iter().for_each(|z| z.to_bits().hash(h));
    }
}

impl Tops {
    /// Where the layer below ends, and the layer itself.
    pub(crate) fn span(&self, layer: usize) -> Option<[f64; 2]> {
        let &top = self.print_z.get(layer)?;
        Some([layer.checked_sub(1).map_or(0., |below| self.print_z[below]), top])
    }

    pub(crate) fn planes(&self) -> Planes {
        // PrintObjectSlice.cpp, new_layers(). Round the middle once when handing it to the mesh
        // slicer. Averaging two f32 layer boundaries can put a coplanar face on the wrong side
        // before the configured vertex tie policy even sees it.
        let middle = |layer| self.span(layer).map(|[below, top]| 0.5 * (below + top));
        Planes {
            middles: (0..).map_while(middle).map(|z| (z as f32).to_bits()).collect(),
            tops_um: self.print_z.iter().map(|z| (z * 1000.).round() as u64).collect(),
            truncated: self.truncated,
        }
    }
}

/// A layer among those of an object.
struct Height<'a> {
    tops: &'a Tops,
    span: [f64; 2],
}

impl Results for Port<Tops> {
    fn at<'a>(&self, run: &'a Run, layer: LayerId) -> Option<StageResult<'a>> {
        let tops = run.output(self)?;
        let span = tops.span(layer.0)?;
        Some(StageResult::new(Fingerprint::of(&span.map(f64::to_bits)), Height { tops, span }))
    }
}

impl Show for Height<'_> {
    fn facts(&self, out: &mut Facts) {
        let [bottom, top] = self.span;
        out.count("Layers", self.tops.print_z.len());
        out.say("Top of this layer", format!("{top:.3} mm"));
        out.say("Its thickness", format!("{:.3} mm", top - bottom));
        if self.tops.truncated {
            out.say("Above them", "More of the object");
        }
    }
}

/// Where a mesh gets cut. The last bits of the heights do not matter here.
#[derive(Clone, Debug, Hash)]
pub struct Planes {
    middles: Vec<u32>,
    tops_um: Vec<u64>,
    truncated: bool,
}

/// Which layers an object has.
#[derive(Hash)]
pub struct MakeLayers {
    pub section_z: SectionZ,
    pub heights: Heights,
    /// `min_layer_height`, or zero for Studio's default.
    pub least_um: u32,
}

impl MakeLayers {
    /// The input: the top of the object above the bed as bits of millimetres, or none without
    /// a mesh.
    pub(crate) fn object(source: &Source, section_z: SectionZ, z: f32) -> Option<u64> {
        let bounds = source.bounds?;
        let top = match section_z {
            SectionZ::Direct => f64::from(bounds.max[2] + z),
            SectionZ::Centered => {
                let rise = f64::from(z) + f64::from(bounds.min[2]);
                mesh::ObjectFrame::new(bounds).height(bounds) + rise
            }
        };
        Some(top.to_bits())
    }
}

impl Stage for MakeLayers {
    type Input = Option<u64>;
    type Output = Tops;
    const NAME: &'static str = "Layer heights";
    fn settings(&self) -> String {
        let mm = |um: u32| f64::from(um) / 1000.;
        let Heights { first_um, normal_um } = self.heights;
        let least = match self.section_z {
            SectionZ::Direct => String::new(),
            SectionZ::Centered => format!(" · nozzle from {:.2} mm", mm(self.least_um)),
        };
        format!("{:.2} mm · first {:.2} mm{least}", mm(normal_um), mm(first_um))
    }
    fn run(&self, top: &Option<u64>) -> Result<Tops> {
        let object = f64::from_bits(top.ok_or("Empty mesh")?);
        let limit = SliceSettings::MAX_LAYERS;
        let Heights { first_um, normal_um } = self.heights;
        let print_z = match self.section_z {
            SectionZ::Direct => {
                let count = self.heights.settings().layers(object as f32).len() as u64;
                let um = |i: u64| u64::from(first_um) + i * u64::from(normal_um);
                (0..count).map(|i| um(i) as f64 / 1000.).collect()
            }
            SectionZ::Centered => {
                let mm = |um: u32| f64::from(um) / 1000.;
                // min_layer_height_from_nozzle()
                let least = if self.least_um == 0 { 0.07 } else { mm(self.least_um).max(0.01) };
                let [first, height] = [first_um, normal_um].map(mm);
                LayerHeights { first, height, least: least.min(height), object }.tops(limit)
            }
        };
        let truncated = !object.is_finite() || print_z.len() == limit;
        Ok(Tops { print_z, truncated })
    }
    fn bytes(out: &Tops) -> usize {
        size_of::<Tops>() + out.print_z.capacity() * size_of::<f64>()
    }
}

#[derive(Hash)]
pub struct Cut {
    pub side: mesh::PlaneSide,
    pub section_z: SectionZ,
    pub z_bits: u32,
}
impl Stage for Cut {
    type Input = (Artifact<Source>, Artifact<Planes>);
    type Output = Cuts;
    const NAME: &'static str = "Contours";
    const VERSION: u32 = 15;
    fn settings(&self) -> String {
        format!(
            "{:?} Z · {:?} at ties · mesh-centred 10 nm detail",
            self.section_z, self.side
        )
    }
    fn run(&self, (source, planes): &Self::Input) -> Result<Cuts> {
        let z = f32::from_bits(self.z_bits);
        let mesh = &source.mesh;
        let bounds = source.bounds.ok_or("Empty mesh")?;
        let Planes { middles, tops_um, truncated } = &**planes;
        let planes: Vec<_> = middles.iter().copied().map(f32::from_bits).collect();
        let mut open = 0;
        let mut layers = Vec::with_capacity(planes.len());
        let mut detail = Vec::with_capacity(planes.len());
        // Keep the plate's Z registration, but all paths use object-local XY.
        // Bambu Studio v02.09.02.62, ModelVolume::center_geometry_after_creation
        // and TriangleMeshSlicer::transform_mesh_vertices_for_slicing. A
        // float endpoint is centred before scaling. Even a one-unit change
        // here can change a later Douglas–Peucker split at the shell edge.
        let height = match self.section_z {
            SectionZ::Direct => mesh::MeshHeight::Direct,
            SectionZ::Centered => mesh::MeshHeight::Centered,
        };
        let mesh::GridSections { sections, rings } =
            mesh::slice_mesh_in_frame(mesh, z, &planes, self.side, height);
        let audit = sections.audit;
        for ((cuts, extras), grid) in sections.layers.into_iter().zip(sections.omitted).zip(rings) {
            let mut contours = Vec::new();
            let mut offsets = CutDetails::default();
            // Open chains follow the loops and have no exact ring.
            let grid = grid.into_iter().map(Some).chain(std::iter::repeat(None));
            for ((c, omitted), grid) in cuts.into_iter().zip(extras).zip(grid) {
                let project = |p: [f32; 2]| p.map(|v| (f64::from(v) * 1000.).round() as i64);
                let mut points: Ring = c.points.iter().map(|&p| project(p)).collect();
                let Some(mut grid) = grid else {
                    points.dedup();
                    if points.len() > 1 {
                        open += 1;
                        contours.push(Contour {
                            points,
                            closed: false,
                        });
                    }
                    continue;
                };
                let outside =
                    |v: &i64| v.unsigned_abs() > 100_000_000 * 1000 * CutOffset::SCALE as u64;
                if grid.iter().flatten().any(outside) {
                    return Err("Mesh exceeds the polygon coordinate range".into());
                }
                let mut outline = points.clone();
                outline.dedup();
                if outline.len() > 1 && outline.first() == outline.last() {
                    outline.pop();
                }
                // The signed area of a loop that touches itself can be zero.
                let on_line = |&p: &Point| geometry::cross(outline[0], outline[1], p) == 0;
                if outline.len() < 3 || outline.iter().all(on_line) {
                    offsets.0.push(CutRing::hidden(grid));
                    continue;
                }
                let mut ring = CutRing::new(&mut grid, omitted);
                for (i, (&fine, &point)) in grid.iter().zip(&points).enumerate() {
                    let repeated = i > 0 && points[i - 1] == point;
                    let offset = CutOffset::from_grid(fine, point, repeated)?;
                    ring.offsets.push(offset);
                }
                offsets.0.push(ring);
                contours.push(Contour {
                    points: outline,
                    closed: true,
                });
            }
            layers.push(contours);
            detail.push(Artifact::new(offsets));
        }
        // A ring that is a line in micrometres can still have an area. Whether it makes a layer
        // is up to Studio's closing.
        while layers.last().is_some_and(Vec::is_empty)
            && !(self.section_z == SectionZ::Centered && detail.last().is_some_and(|d| d.has_area()))
        {
            layers.pop();
            detail.pop();
        }
        let schedule = LayerSchedule::new(tops_um[..layers.len()].to_vec())?;
        Ok(Cuts {
            source_bounds: [bounds.min, bounds.max].map(|p| p.map(f32::to_bits)),
            mesh: Artifact::new(audit),
            detail: LayerStack::new(schedule.clone(), detail)?,
            layers: LayerStack::new(schedule, layers.into_iter().map(Artifact::new).collect())?,
            open,
            truncated: *truncated,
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

    pub(crate) fn origin(self) -> Point {
        self.0
    }

    pub(crate) fn local(self, p: Point) -> Point {
        [p[0] - self.0[0], p[1] - self.0[1]]
    }

    pub(crate) fn source_mm(self, xy: [f32; 2]) -> [f64; 2] {
        std::array::from_fn(|i| f64::from(xy[i]) + self.0[i] as f64 / (1000 * Self::SCALE) as f64)
    }

    pub(crate) fn placement(self, xy: [f64; 2]) -> Point {
        std::array::from_fn(|i| {
            (xy[i] * 1000. + self.0[i] as f64 / Self::SCALE as f64).round() as i64
        })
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
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        format!(
            "Nonzero winding · {} µm gap closing radius",
            self.closing_radius_um
        )
    }
    fn run(&self, c: &Contours) -> Result<Regions> {
        let rings: Vec<_> = c.iter().filter(|c| c.closed).map(|c| c.points.clone()).collect();
        let material = geometry::loop_material(&rings)?;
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
        let fraction = f64::from(density.percent() as f32 / 100.);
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
                full: self.density == Density::FULL,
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
mod tests {
    use super::*;
    use crate::slices::{CloseCuts, Rings};
    use pipeline::Fingerprint;

    /// Layers of the default heights, with the mesh on the bed.
    fn cut(mesh: Mesh, side: mesh::PlaneSide, section_z: SectionZ) -> Cuts {
        let source = Source::new(Arc::new(mesh));
        let top = MakeLayers::object(&source, section_z, 0.);
        let heights = mesh::SliceSettings::default().into();
        let tops = MakeLayers { section_z, heights, least_um: 80 }.run(&top).unwrap();
        let input = (Artifact::new(source), Artifact::new(tops.planes()));
        Cut { side, section_z, z_bits: 0_f32.to_bits() }.run(&input).unwrap()
    }

    #[test]
    fn fine_cut_restores_the_original_frame_of_an_off_centre_mesh() {
        let mesh = Mesh::cuboid([8192.25, -16384.125, 0.], [8194.25, -16383.125, 0.2]);
        let cuts = cut(mesh, mesh::PlaneSide::default(), SectionZ::default());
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
            cut(mesh, mesh::PlaneSide::default(), SectionZ::default())
        };
        let narrow = slots(0.0977);
        let wide = slots(0.0983);
        assert_eq!(narrow.layers[0].fingerprint(), wide.layers[0].fingerprint());
        assert_ne!(narrow.detail[0].fingerprint(), wide.detail[0].fingerprint());
        let close = |cuts: &Cuts| {
            let input = (cuts.layers[0].clone(), cuts.detail[0].clone());
            let closed = CloseCuts {
                radius_um: 49,
                simplify: true,
                frame: SectionFrame::default(),
            }
            .run(&input)
            .unwrap();
            Quantize.run(&Rings.run(&closed).unwrap()).unwrap()
        };
        assert_eq!(close(&narrow).len(), 1);
        assert_eq!(close(&wide).len(), 2);
    }

    #[test]
    fn meshes_with_one_key_have_the_same_cuts() {
        let keys = |zero: f32| {
            let mesh = Mesh::cuboid([zero; 3], [2., 4., 0.2]);
            let source = Fingerprint::of(&Source::new(Arc::new(mesh.clone())));
            let cuts = cut(mesh, mesh::PlaneSide::default(), SectionZ::default());
            [source, Fingerprint::of(&cuts)]
        };
        assert_eq!(keys(0.), keys(-0.));
    }

    /// The import turns a mesh as a whole, so one of its bodies can stay
    /// inside out. Studio's nonzero union still makes it material.
    #[test]
    fn a_body_that_stays_inside_out_is_material() {
        let mut mesh = Mesh::cuboid([0.; 3], [20., 20., 0.2]);
        let small = Mesh::cuboid([30., 0., 0.], [40., 10., 0.2]);
        for triangle in small.positions.as_chunks::<3>().0 {
            mesh.positions.extend(triangle.iter().rev());
        }
        mesh.normals
            .extend(small.normals.iter().map(|n| n.map(|v| -v)));
        let cuts = cut(mesh, mesh::PlaneSide::default(), SectionZ::default());
        let regions = |rings: &[Ring]| {
            let mut areas: Vec<_> = rings.iter().map(|r| geometry::twice_area(r) / 2).collect();
            areas.sort();
            areas
        };
        let coarse = Normalize {
            closing_radius_um: 0,
        }
        .run(&cuts.layers[0])
        .unwrap();
        assert_eq!(regions(&coarse), [100_000_000, 400_000_000]);
        let closed = CloseCuts {
            radius_um: 49,
            simplify: true,
            frame: SectionFrame::default(),
        }
        .run(&(cuts.layers[0].clone(), cuts.detail[0].clone()))
        .unwrap();
        let fine = Rings.run(&closed).unwrap();
        assert_eq!(regions(&Quantize.run(&fine).unwrap()), regions(&coarse));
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
        let mut ring = CutRing::new(&mut grid, omitted);
        assert_eq!(grid, points.map(CutOffset::fine));
        for (point, &coarse) in points.into_iter().zip(&contour.points) {
            ring.offsets.push(CutOffset::new(point, coarse, false));
        }
        assert_eq!(
            ring.restore(&contour),
            vec![[0, 0], [49000, 1], [100000, 1], [100000, 100000]]
        );

        // A cuboid still has a single reusable closure input across heights.
        let mesh = Mesh::cuboid([0.; 3], [8., 4., 1.]);
        let cuts = cut(mesh, mesh::PlaneSide::default(), SectionZ::default());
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
    fn detail_keeps_every_loop_of_the_mesh_slicer() {
        // A bar with slanted walls, and a splinter thinner than a micron.
        let mut mesh = Mesh::cuboid([-3.3, 0.1, 0.], [4.7, 9.9, 3.]);
        for p in mesh.positions.iter_mut().filter(|p| p[2] > 0.) {
            *p = [p[0] * 0.9 + 0.123, p[1] * 1.1 - p[0] * 0.07, p[2]];
        }
        let splinter = Mesh::cuboid([5., 0., 0.], [5.0004, 3., 3.]);
        mesh.positions.extend(splinter.positions);
        mesh.normals.extend(splinter.normals);
        let cuts = cut(mesh.clone(), mesh::PlaneSide::Below, SectionZ::Centered);
        let planes: Vec<f32> = (0..cuts.layers.len())
            .map(|i| ((400 * i + 200) as f64 / 2000.) as f32)
            .collect();
        let exact = mesh::slice_mesh_in_frame(
            &mesh,
            0.,
            &planes,
            mesh::PlaneSide::Below,
            mesh::MeshHeight::Centered,
        );
        assert_eq!((cuts.layers.len(), exact.rings.len()), (15, 15));
        let mut dropped = 0;
        for (i, exact) in exact.rings.iter().enumerate() {
            assert_eq!((exact.len(), cuts.layers[i].len()), (2, 1));
            let rings = cuts.detail[i].rings(&cuts.layers[i]);
            assert_eq!(rings.len(), exact.len());
            for (ring, exact) in rings.iter().zip(exact) {
                let mut kept = ring.iter().peekable();
                for (k, p) in exact.iter().enumerate() {
                    if kept.next_if_eq(&p).is_some() {
                        continue;
                    }
                    dropped += 1;
                    let n = exact.len();
                    let (a, b) = (exact[(k + n - 1) % n], exact[(k + 1) % n]);
                    assert_eq!(geometry::cross(a, b, *p), 0);
                    assert!(p != &a && p != &b);
                    assert!((0..2).all(|d| p[d] >= a[d].min(b[d]) && p[d] <= a[d].max(b[d])));
                }
                assert!(kept.next().is_none());
            }
        }
        assert!(dropped > 0);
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

    /// Studio adapts the width of top lines to each area.
    #[test]
    fn strokes_have_the_width_of_their_run() {
        let runs = [(1, 426), (3, 430)];
        let runs = runs.map(|(end, width_um)| SkinRun { pass: 0, end, width_um }).into();
        let segments = vec![[[0, 0], [1, 0]]; 4];
        let paths = InfillPaths { runs, width_um: 420, segments };
        assert_eq!([0, 1, 2, 3].map(|i| paths.stroke(i).1), [426, 430, 430, 420]);
    }
}

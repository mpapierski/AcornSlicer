use crate::{
    Density, Heights,
    geometry::{self, Point, Ring, Segment},
};
use mesh::Mesh;
use pipeline::{Artifact, LayerSchedule, LayerStack, Result, Stage};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub const LINE_WIDTH_UM: i64 = 450;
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
#[derive(Hash)]
pub struct Cuts {
    source_bounds: [[u32; 3]; 2],
    pub mesh: Artifact<mesh::MeshAudit>,
    pub layers: LayerStack<Contours>,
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
#[derive(Hash)]
pub struct InfillPaths {
    pub width_um: i64,
    pub segments: Vec<Segment>,
}
impl InfillPaths {
    pub(crate) fn stroke(&self, index: usize) -> (&[Point], i64) {
        (&self.segments[index], self.width_um)
    }
}
#[derive(Hash)]
pub struct Perimeters {
    pub walls: Artifact<WallPaths>,
    /// In Studio mode the last wall centres are retained until gap coverage is known.
    pub interior: Artifact<Regions>,
    pub(crate) residual: Artifact<crate::classic::Residual>,
}

fn ring_bytes(r: &Ring) -> usize {
    r.capacity() * size_of::<Point>()
}

#[derive(Hash)]
pub struct Cut {
    pub side: mesh::PlaneSide,
    pub heights: Heights,
    pub z_bits: u32,
}
impl Stage for Cut {
    type Input = Source;
    type Output = Cuts;
    const NAME: &'static str = "Contours";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "{:.2} mm · first {:.2} mm · {:?} at ties",
            self.heights.normal_um as f32 / 1000.,
            self.heights.first_um as f32 / 1000.,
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
        let planes: Vec<_> = spans.iter().map(mesh::LayerSpan::slice_z).collect();
        let mut open = 0;
        let mut layers = Vec::with_capacity(spans.len());
        // Keep the plate's Z registration, but all paths use object-local XY.
        let (slices, audit) = mesh::slice_mesh_checked(&mesh.positions, [0., 0., z], &planes, self.side);
        for cuts in slices {
            let mut contours = Vec::new();
            for c in cuts {
                let mut points = Vec::with_capacity(c.points.len());
                for p in c.points {
                    if p.iter().any(|v| !v.is_finite() || v.abs() > 1e8) {
                        return Err("Mesh exceeds the polygon coordinate range".into());
                    }
                    points.push(p.map(|v| (v as f64 * 1000.).round() as i64));
                }
                points.dedup();
                if c.closed && points.len() > 1 && points.first() == points.last() {
                    points.pop();
                }
                if points.len() < 2 {
                    continue;
                }
                let closed = c.closed && points.len() >= 3;
                open += usize::from(!closed);
                contours.push(Contour { points, closed });
            }
            layers.push(contours);
        }
        while layers.last().is_some_and(Vec::is_empty) {
            layers.pop();
        }
        let tops = (0..layers.len())
            .map(|i| u64::from(self.heights.first_um) + i as u64 * u64::from(self.heights.normal_um))
            .collect();
        let schedule = LayerSchedule::new(tops)?;
        Ok(Cuts {
            source_bounds: [bounds.min, bounds.max].map(|p| p.map(f32::to_bits)),
            mesh: Artifact::new(audit),
            layers: LayerStack::new(schedule, layers.into_iter().map(Artifact::new).collect())?,
            open,
            truncated,
        })
    }
    fn bytes(o: &Cuts) -> usize {
        o.layers
            .iter()
            .map(|layer| {
                size_of::<u64>()
                    + size_of::<Artifact<Contours>>()
                    + size_of::<Contours>()
                    + layer.capacity() * size_of::<Contour>()
                    + layer.iter().map(|c| ring_bytes(&c.points)).sum::<usize>()
            })
            .sum()
    }
}

#[derive(Hash)]
pub struct Normalize;
impl Stage for Normalize {
    type Input = Contours;
    type Output = Regions;
    const NAME: &'static str = "Regions";
    fn settings(&self) -> String {
        "Closed loops · positive winding".into()
    }
    fn run(&self, c: &Contours) -> Result<Regions> {
        let rings: Vec<_> = c.iter().filter(|c| c.closed).map(|c| c.points.clone()).collect();
        geometry::normalize(&rings)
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
    type Input = Regions;
    type Output = Perimeters;
    const NAME: &'static str = "Walls";
    const VERSION: u32 = 2;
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
    fn run(&self, layer: &Regions) -> Result<Perimeters> {
        if let Some(s) = self.studio {
            return crate::classic::perimeters(self, s, layer);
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
            width_um: self.line.width_um,
            segments,
        })
    }
    fn bytes(p: &InfillPaths) -> usize {
        size_of::<InfillPaths>() + p.segments.capacity() * size_of::<Segment>()
    }
}

pub fn path_bytes(p: &WallPaths) -> usize {
    size_of::<WallPaths>()
        + p.loops.capacity() * size_of::<Wall>()
        + p.loops.iter().map(|w| ring_bytes(&w.points)).sum::<usize>()
}

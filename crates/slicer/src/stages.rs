use crate::{
    Density, Heights,
    geometry::{self, Point, Ring, Segment},
};
use mesh::Mesh;
use pipeline::{Artifact, LayerSchedule, LayerStack, Result, Stage};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub const LINE_WIDTH_UM: i64 = 450;
pub struct Source(pub Arc<Mesh>);
impl Hash for Source {
    fn hash<H: Hasher>(&self, h: &mut H) {
        for p in &self.0.positions {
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
    pub layers: LayerStack<Contours>,
    pub open: usize,
    pub truncated: bool,
}
pub type Regions = Vec<Ring>;
#[derive(Hash)]
pub struct Wall {
    pub width_um: i64,
    pub depth: u8,
    pub points: Ring,
}
#[derive(Hash)]
pub struct WallPaths {
    pub loops: Vec<Wall>,
}
#[derive(Hash)]
pub struct InfillPaths {
    pub width_um: i64,
    pub segments: Vec<Segment>,
}
#[derive(Hash)]
pub struct Perimeters {
    pub walls: Artifact<WallPaths>,
    pub interior: Artifact<Regions>,
}

fn ring_bytes(r: &Ring) -> usize {
    r.capacity() * size_of::<Point>()
}

#[derive(Hash)]
pub struct Cut {
    pub heights: Heights,
    pub z_bits: u32,
}
impl Stage for Cut {
    type Input = Source;
    type Output = Cuts;
    const NAME: &'static str = "Contours";
    fn settings(&self) -> String {
        format!(
            "{:.2} mm · first {:.2} mm",
            self.heights.normal_um as f32 / 1000.,
            self.heights.first_um as f32 / 1000.
        )
    }
    fn run(&self, source: &Source) -> Result<Cuts> {
        let z = f32::from_bits(self.z_bits);
        let mesh = &source.0;
        let height = mesh.bounds().ok_or("Empty mesh")?.max[2] + z;
        let spans = self.heights.settings().layers(height);
        let truncated = !height.is_finite() || spans.last().is_some_and(|s| s.top < height - 1e-6);
        let planes: Vec<_> = spans.iter().map(mesh::LayerSpan::slice_z).collect();
        let mut open = 0;
        let mut layers = Vec::with_capacity(spans.len());
        // Keep the plate's Z registration, but all paths use object-local XY.
        for cuts in mesh::slice_mesh(&mesh.positions, [0., 0., z], &planes) {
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
    pub outer_um: i64,
    pub inner_um: i64,
}
impl Stage for Classic {
    type Input = Regions;
    type Output = Perimeters;
    const NAME: &'static str = "Walls";
    fn settings(&self) -> String {
        if self.count == 0 {
            return "No walls".into();
        }
        if self.count == 1 {
            return format!("1 wall · {:.3} mm", self.outer_um as f32 / 1000.);
        }
        format!(
            "{} walls · outer {:.3} / inner {:.3} mm",
            self.count,
            self.outer_um as f32 / 1000.,
            self.inner_um as f32 / 1000.
        )
    }
    fn run(&self, layer: &Regions) -> Result<Perimeters> {
        let mut walls = vec![];
        let interior = if self.count == 0 || layer.is_empty() {
            layer.clone()
        } else {
            let mut offsets = geometry::Insets::new(layer);
            let mut inset = 0;
            for depth in 0..self.count {
                let width_um = if depth == 0 { self.outer_um } else { self.inner_um };
                if width_um <= 0 {
                    return Err("Wall width must be positive".into());
                }
                let distance = inset + width_um / 2;
                inset += width_um;
                let loops = offsets.at(distance)?;
                if loops.is_empty() {
                    break;
                }
                walls.extend(loops.into_iter().map(|points| Wall {
                    depth,
                    points,
                    width_um,
                }));
            }
            offsets.at(inset)?
        };
        Ok(Perimeters {
            walls: Artifact::new(WallPaths { loops: walls }),
            interior: Artifact::new(interior),
        })
    }
    fn bytes(p: &Perimeters) -> usize {
        size_of::<Perimeters>() + path_bytes(&p.walls) + Normalize::bytes(&p.interior)
    }
}

#[derive(Hash, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Horizontal,
    Vertical,
}

#[derive(Hash)]
pub struct Rectilinear {
    pub density: Density,
    pub width_um: i64,
}
impl Stage for Rectilinear {
    type Input = (Artifact<Regions>, Artifact<Direction>);
    type Output = InfillPaths;
    const NAME: &'static str = "Infill";
    fn settings(&self) -> String {
        format!(
            "{}% · 0° / 90° · {:.2} mm",
            self.density.percent(),
            self.width_um as f32 / 1000.
        )
    }
    fn run(&self, (area, direction): &Self::Input) -> Result<InfillPaths> {
        let segments = geometry::lines(
            area,
            **direction == Direction::Vertical,
            self.width_um,
            geometry::Pattern::Sparse(self.density.percent()),
        )?;
        Ok(InfillPaths {
            width_um: self.width_um,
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

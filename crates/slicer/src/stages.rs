use crate::{
    Density, Heights,
    geometry::{self, Point, Ring, Segment},
};
use mesh::Mesh;
use pipeline::{Artifact, Result, Stage};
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
#[derive(Hash)]
pub struct Contours {
    pub layers: Vec<Vec<Contour>>,
    pub open: usize,
    pub truncated: bool,
}
#[derive(Hash)]
pub struct Regions(pub Vec<Vec<Ring>>);
#[derive(Hash)]
pub struct Wall {
    pub depth: u8,
    pub points: Ring,
}
#[derive(Hash)]
pub struct WallPaths {
    pub width_um: i64,
    pub layers: Vec<Vec<Wall>>,
}
#[derive(Hash)]
pub struct InfillPaths {
    pub width_um: i64,
    pub layers: Vec<Vec<Segment>>,
}
#[derive(Hash)]
pub struct Perimeters {
    pub walls: Artifact<WallPaths>,
    pub interior: Artifact<Regions>,
}

fn bytes<T>(layers: &[Vec<T>], nested: impl Fn(&T) -> usize) -> usize {
    size_of_val(layers)
        + layers
            .iter()
            .map(|v| v.capacity() * size_of::<T>() + v.iter().map(&nested).sum::<usize>())
            .sum::<usize>()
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
    type Output = Contours;
    const NAME: &'static str = "Contours";
    fn settings(&self) -> String {
        format!(
            "{:.2} mm · first {:.2} mm",
            self.heights.normal_um as f32 / 1000.,
            self.heights.first_um as f32 / 1000.
        )
    }
    fn run(&self, source: &Source) -> Result<Contours> {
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
        Ok(Contours {
            layers,
            open,
            truncated,
        })
    }
    fn bytes(o: &Contours) -> usize {
        bytes(&o.layers, |c| ring_bytes(&c.points))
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
        c.layers
            .iter()
            .map(|layer| {
                let rings: Vec<_> = layer
                    .iter()
                    .filter(|c| c.closed)
                    .map(|c| c.points.clone())
                    .collect();
                geometry::normalize(&rings)
            })
            .collect::<Result<_>>()
            .map(Regions)
    }
    fn bytes(r: &Regions) -> usize {
        bytes(&r.0, ring_bytes)
    }
}

#[derive(Hash)]
pub struct Classic {
    pub count: u8,
    pub width_um: i64,
}
impl Stage for Classic {
    type Input = Regions;
    type Output = Perimeters;
    const NAME: &'static str = "Walls";
    fn settings(&self) -> String {
        format!("{} × {:.2} mm", self.count, self.width_um as f32 / 1000.)
    }
    fn run(&self, regions: &Regions) -> Result<Perimeters> {
        let mut layers = Vec::with_capacity(regions.0.len());
        let mut inside = Vec::with_capacity(layers.capacity());
        for layer in &regions.0 {
            let mut walls = vec![];
            let interior = if self.count == 0 || layer.is_empty() {
                layer.clone()
            } else {
                let mut offsets = geometry::Insets::new(layer);
                for depth in 0..self.count {
                    let distance = self.width_um * i64::from(depth) + self.width_um / 2;
                    let loops = offsets.at(distance)?;
                    if loops.is_empty() {
                        break;
                    }
                    walls.extend(loops.into_iter().map(|points| Wall { depth, points }));
                }
                offsets.at(self.width_um * i64::from(self.count))?
            };
            layers.push(walls);
            inside.push(interior);
        }
        Ok(Perimeters {
            walls: Artifact::new(WallPaths {
                width_um: self.width_um,
                layers,
            }),
            interior: Artifact::new(Regions(inside)),
        })
    }
    fn bytes(p: &Perimeters) -> usize {
        path_bytes(&p.walls) + Normalize::bytes(&p.interior)
    }
}

#[derive(Hash)]
pub struct Rectilinear {
    pub density: Density,
    pub width_um: i64,
}
impl Stage for Rectilinear {
    type Input = Regions;
    type Output = InfillPaths;
    const NAME: &'static str = "Infill";
    fn settings(&self) -> String {
        format!(
            "{}% · 0° / 90° · {:.2} mm",
            self.density.percent(),
            self.width_um as f32 / 1000.
        )
    }
    fn run(&self, areas: &Regions) -> Result<InfillPaths> {
        let layers = areas
            .0
            .iter()
            .enumerate()
            .map(|(i, r)| geometry::lines(r, i % 2 == 1, self.width_um, self.density.percent()))
            .collect::<Result<_>>()?;
        Ok(InfillPaths {
            width_um: self.width_um,
            layers,
        })
    }
    fn bytes(p: &InfillPaths) -> usize {
        bytes(&p.layers, |_| 0)
    }
}
pub fn path_bytes(p: &WallPaths) -> usize {
    bytes(&p.layers, |w| ring_bytes(&w.points))
}

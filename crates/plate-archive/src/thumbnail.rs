//! Orthographic plate previews from the placed triangles. No graphics device,
//! external assets, or dependence on the path plan. The top and pick maps use
//! identical raster coverage and machine-space bed coordinates.
use mesh::{Mesh, Vec3};
use pipeline::{Result, Stage};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub(super) struct Shape(pub Arc<Mesh>);
impl Hash for Shape {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let Self(mesh) = self;
        for p in &mesh.positions {
            p.map(f32::to_bits).hash(state);
        }
    }
}

#[derive(Hash)]
pub(super) struct Render {
    pub offset_um: [i64; 3],
    pub bed_um: [u32; 2],
    pub color: [u8; 3],
    pub pick_id: u32,
}

#[derive(Hash)]
pub(super) struct Images {
    pub files: [(&'static str, Vec<u8>); 5],
}

fn rgb_png(rgba: &[u8], side: u32) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    let mut encoder = png::Encoder::new(&mut buffer, side, side);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(buffer)
}

const SIDE: usize = 512;
const SIZE: usize = SIDE * SIDE;
struct Surface {
    depth: Vec<f32>,
    shade: Vec<u8>,
}
impl Surface {
    fn new() -> Self {
        Self {
            depth: vec![f32::NEG_INFINITY; SIZE],
            shade: vec![0; SIZE],
        }
    }
    fn triangle(&mut self, p: [Vec3; 3], shade: u8) {
        let [a, b, c] = p;
        let edge =
            |a: Vec3, b: Vec3, x: f32, y: f32| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
        let area = edge(a, b, c[0], c[1]);
        if area.abs() < 1e-8 {
            return;
        }
        let range = |axis: usize| {
            let lo = a[axis].min(b[axis]).min(c[axis]).floor() as usize;
            let hi = a[axis].max(b[axis]).max(c[axis]).ceil() as usize;
            lo..hi.min(SIDE)
        };
        for row in range(1) {
            for col in range(0) {
                let x = col as f32 + 0.5;
                let y = row as f32 + 0.5;
                let u = edge(b, c, x, y) / area;
                let v = edge(c, a, x, y) / area;
                let w = 1. - u - v;
                if u.min(v).min(w) < -1e-5 {
                    continue;
                }
                let z = u * a[2] + v * b[2] + w * c[2];
                let i = row * SIDE + col;
                if z > self.depth[i] {
                    self.depth[i] = z;
                    self.shade[i] = shade;
                }
            }
        }
    }
    fn pixels(&self, color: [u8; 3], lit: bool) -> Vec<u8> {
        let mut pixels = vec![0; 4 * SIZE];
        for (out, &shade) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(&self.shade) {
            if shade != 0 {
                let rgb = if lit {
                    color.map(|c| (u32::from(c) * u32::from(shade) / 255) as u8)
                } else {
                    color
                };
                out[..3].copy_from_slice(&rgb);
                out[3] = 255;
            }
        }
        pixels
    }
}

fn small(image: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SIZE / 4);
    for row in (0..SIDE).step_by(4) {
        for col in (0..SIDE).step_by(4) {
            let mut sum = [0_u32; 4];
            for dy in 0..4 {
                let i = ((row + dy) * SIDE + col) * 4;
                for p in image[i..i + 16].as_chunks::<4>().0 {
                    for k in 0..4 {
                        sum[k] += u32::from(p[k]);
                    }
                }
            }
            let count = (sum[3] / 255).max(1);
            out.extend((0..3).map(|k| (sum[k] / count) as u8));
            out.push((sum[3] / 16) as u8);
        }
    }
    out
}

fn shade([a, b, c]: [Vec3; 3]) -> u8 {
    let [x, y, z] = std::array::from_fn(|i| b[i] - a[i]);
    let [u, v, w] = std::array::from_fn(|i| c[i] - a[i]);
    let (nx, ny, nz) = (y * w - z * v, z * u - x * w, x * v - y * u);
    let length = nx.hypot(ny).hypot(nz).max(f32::MIN_POSITIVE);
    let light = (-0.28 * nx - 0.44 * ny + 0.85 * nz) / length;
    (137. + 116. * light.clamp(-0.55, 1.)) as u8
}

impl Stage for Render {
    type Input = Shape;
    type Output = Images;
    const NAME: &'static str = "Plate thumbnails";
    fn settings(&self) -> String {
        format!("512 and 128 px · object {}", self.pick_id)
    }
    fn run(&self, shape: &Shape) -> Result<Images> {
        let mesh = &shape.0;
        let bounds = mesh.bounds().ok_or("Empty thumbnail input")?;
        let center = bounds.center();
        let size = bounds.size();
        let side = SIDE as f32;
        let scale = 0.84 * side / size[0].hypot(size[1]).hypot(size[2]);
        let offset = self.offset_um.map(|s| s as f32 / 1000.);
        let bed = self.bed_um.map(|s| s as f32 / 1000.);
        let mut model = Surface::new();
        let mut top = Surface::new();
        for &vertices in mesh.positions.as_chunks::<3>().0 {
            let light = shade(vertices);
            let projected = vertices.map(|p| {
                let [x, y, z] = std::array::from_fn(|i| (p[i] - center[i]) * scale);
                let u = 0.8 * x + 0.6 * y;
                let v = 0.6 * x - 0.8 * y;
                [side / 2. + u, side / 2. + 0.6 * v - 0.8 * z, 0.8 * v + 0.6 * z]
            });
            model.triangle(projected, light);
            top.triangle(
                vertices.map(|[x, y, z]| {
                    [
                        side * (x + offset[0]) / bed[0],
                        side * (1. - (y + offset[1]) / bed[1]),
                        z,
                    ]
                }),
                light,
            );
        }
        if !top.shade.iter().any(|&v| v > 0) || !model.shade.iter().any(|&v| v > 0) {
            return Err("Object too small for plate images".into());
        }
        let rgba = model.pixels(self.color, true);
        let [r, g, b, _] = self.pick_id.to_le_bytes();
        Ok(Images {
            files: [
                ("Metadata/plate_1.png", rgb_png(&rgba, 512)?),
                ("Metadata/plate_1_small.png", rgb_png(&small(&rgba), 128)?),
                (
                    "Metadata/plate_no_light_1.png",
                    rgb_png(&model.pixels(self.color, false), 512)?,
                ),
                ("Metadata/top_1.png", rgb_png(&top.pixels(self.color, true), 512)?),
                (
                    "Metadata/pick_1.png",
                    rgb_png(&top.pixels([r, g, b], false), 512)?,
                ),
            ],
        })
    }
    fn bytes(out: &Images) -> usize {
        out.files.iter().map(|(_, data)| data.capacity()).sum()
    }
}

use super::{Stroke, Strokes};
use crate::{Point, Ring};
use gcode::{ArcMove, Instruction, State, Step, parse};
use pipeline::{Artifact, LayerSchedule, LayerStack, Result, Stage};
use std::collections::BTreeMap;

/// Commanded usage before the footprint union. Repeated passes still consume
/// filament. Integer lengths keep accumulation independent of execution order.
#[derive(Clone, Copy, Default, Hash)]
pub struct Usage {
    pub moves: usize,
    pub path_nm: u64,
    pub filament_nm: u64,
    pub min_width_um: i64,
    pub max_width_um: i64,
    width_path: i128,
}

impl Usage {
    pub fn include(&mut self, other: Self) {
        if other.moves == 0 {
            return;
        }
        self.min_width_um = if self.moves == 0 {
            other.min_width_um
        } else {
            self.min_width_um.min(other.min_width_um)
        };
        self.max_width_um = self.max_width_um.max(other.max_width_um);
        self.moves += other.moves;
        self.path_nm += other.path_nm;
        self.filament_nm += other.filament_nm;
        self.width_path += other.width_path;
    }

    pub fn mean_width_mm(self) -> Option<f64> {
        (self.path_nm > 0).then(|| self.width_path as f64 / self.path_nm as f64 / 1000.)
    }
}

#[derive(Hash)]
pub struct Deposits {
    pub roles: BTreeMap<String, Usage>,
    pub(super) strokes: Artifact<Strokes>,
}

// X1C coordinates and width tags are in mm. Bound inputs before passing them
// to the integer polygon kernel or allocating arc vertices.
fn um(mm: f64) -> Result<i64> {
    if !mm.is_finite() || mm.abs() > 10_000. {
        return Err("Out-of-range coordinate".into());
    }
    Ok((mm * 1000.).round() as i64)
}

fn tag(text: &str) -> Result<i64> {
    let v = um(text
        .trim()
        .parse()
        .map_err(|_| format!("Invalid dimension {text}"))?)?;
    if v <= 0 {
        return Err(format!("Expected a positive dimension, got {text}"));
    }
    Ok(v)
}

fn xy(x: f64, y: f64) -> Result<Point> {
    Ok([um(x)?, um(y)?])
}

fn centerline(step: &Step, z_um: i64, arc: Option<ArcMove>, length: f64) -> Result<Ring> {
    let ([Some(x), Some(y), Some(z)], [Some(u), Some(v), Some(w)]) =
        (step.before.xyz, step.after.xyz)
    else {
        return Err("Unknown model position".into());
    };
    if um(z)? != z_um || um(w)? != z_um {
        return Err(format!(
            "Extrusion Z {z} to {w} mm disagrees with layer top {z_um} µm"
        ));
    }
    let mut points = vec![xy(x, y)?];
    if let Some(arc) = arc {
        // State has already checked the radius, direction and full turns.
        // On a planar arc, r * theta² / 8 bounds chord sagitta (1 µm).
        let [i, j] = arc.center_offset;
        let radius = i.hypot(j);
        let sweep = length / radius * if arc.clockwise { -1. } else { 1. };
        let count = (sweep.abs() / (0.008 / radius).sqrt().min(0.2)).ceil();
        if !(1.0..=1_000_000.).contains(&count) {
            return Err("Invalid or excessive arc subdivision".into());
        }
        for k in 1..count as usize {
            let (s, c) = (sweep * k as f64 / count).sin_cos();
            points.push(xy(x + i - i * c + j * s, y + j - i * s - j * c)?);
        }
    }
    points.push(xy(u, v)?);
    points.dedup();
    if points.len() < 2 {
        return Err("Extrusion below 1 µm XY resolution".into());
    }
    if points.iter().cmp(points.iter().rev()).is_gt() {
        points.reverse();
    }
    Ok(points)
}

#[derive(Default)]
struct Layer {
    z_um: Option<i64>,
    strokes: Strokes,
    roles: BTreeMap<String, Usage>,
}

impl Layer {
    fn record(
        &mut self,
        step: &Step,
        arc: Option<ArcMove>,
        role: &str,
        width: Option<i64>,
    ) -> Result<()> {
        let filament = step.delta_e.ok_or("Unknown extrusion")?;
        if filament <= 0. {
            return Ok(());
        }
        let length = step.distance.ok_or("Unknown deposition length")?;
        if length == 0. {
            return Ok(()); // stationary prime
        }
        if !step.before.millimetres
            || !length.is_finite()
            || !filament.is_finite()
            || filament > 10_000.
        {
            return Err("Expected finite metric deposition".into());
        }
        let z = self.z_um.ok_or("Missing Z_HEIGHT")?;
        let width_um = width.ok_or("Missing LINE_WIDTH")?;
        if role.is_empty() {
            return Err("Missing FEATURE".into());
        }
        let points = centerline(step, z, arc, length)?;
        let path_nm = (length * 1e6).round() as u64;
        self.roles
            .entry(role.to_owned())
            .or_default()
            .include(Usage {
                moves: 1,
                path_nm,
                filament_nm: (filament * 1e6).round() as u64,
                min_width_um: width_um,
                max_width_um: width_um,
                width_path: i128::from(path_nm) * i128::from(width_um),
            });
        self.strokes
            .entry(role.to_owned())
            .or_default()
            .push(Stroke { width_um, points });
        Ok(())
    }

    fn finish(mut self) -> Result<(u64, Artifact<Deposits>)> {
        let top = self.z_um.ok_or("Missing Z_HEIGHT")? as u64;
        for paths in self.strokes.values_mut() {
            // Order, direction, feed rate and duplicate passes do not affect
            // nominal coverage. Keep the uncollapsed usage alongside it.
            paths.sort_unstable();
            paths.dedup();
        }
        Ok((
            top,
            Artifact::new(Deposits {
                roles: self.roles,
                strokes: Artifact::new(self.strokes),
            }),
        ))
    }
}

#[derive(Hash)]
pub(super) struct Read;
impl Stage for Read {
    type Input = String;
    type Output = LayerStack<Deposits>;
    const NAME: &'static str = "Replay tagged deposits";
    fn settings(&self) -> String {
        "Model XY · positive moving E · 1 µm arc tolerance".into()
    }
    fn run(&self, text: &String) -> Result<Self::Output> {
        let mut state = State::default();
        let mut layers = vec![];
        let mut active = false;
        let mut role = "";
        let mut width = None;
        let mut tool = None;
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line == "; MACHINE_END_GCODE_START" {
                break;
            }
            if line == "; CHANGE_LAYER" {
                active = true;
                layers.push(Layer::default());
                continue;
            }
            if let Some(feature) = line.strip_prefix("; FEATURE: ") {
                if feature == "Custom" {
                    active = false;
                    role = "";
                    width = None;
                } else if active {
                    role = feature.trim();
                }
                continue;
            }
            // Inherit positioning and extrusion modes from the preamble.
            let op = parse(line);
            let step = state.apply(&op);
            if !active {
                continue;
            }
            let number = layers.len();
            let at = |msg: String| format!("Layer {number}, line {} · {msg}", n + 1);
            let layer = layers.last_mut().unwrap();
            if let Some(value) = line.strip_prefix("; Z_HEIGHT:") {
                if layer.z_um.replace(tag(value).map_err(at)?).is_some() {
                    return Err(at("Duplicate Z_HEIGHT".into()));
                }
            } else if let Some(value) = line.strip_prefix("; LINE_WIDTH:") {
                width = Some(tag(value).map_err(at)?);
            } else {
                let arc = match op {
                    Instruction::Linear { .. } => None,
                    Instruction::Arc { arc, .. } => Some(arc),
                    Instruction::Invalid(_) => {
                        return Err(at(format!("Invalid instruction {line}")));
                    }
                    Instruction::Unknown(_) if line.starts_with(['G', 'g']) => {
                        return Err(at(format!("Unsupported instruction {line}")));
                    }
                    _ => continue,
                };
                if step.delta_e.is_some_and(|e| e > 0.)
                    && step.distance.is_some_and(|d| d > 0.)
                    && *tool.get_or_insert(step.before.tool) != step.before.tool
                {
                    return Err(at("Multiple deposition tools".into()));
                }
                layer.record(&step, arc, role, width).map_err(at)?;
            }
        }
        if layers.iter().all(|l| l.roles.is_empty()) {
            return Err("No tagged model deposits".into());
        }
        let (tops, deposits) = layers
            .into_iter()
            .map(Layer::finish)
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .unzip();
        LayerStack::new(LayerSchedule::new(tops)?, deposits)
    }

    fn bytes(out: &Self::Output) -> usize {
        out.iter()
            .map(|d| {
                size_of::<Deposits>()
                    + d.roles.len() * size_of::<Usage>()
                    + d.strokes
                        .values()
                        .map(|paths| {
                            paths.capacity() * size_of::<Stroke>()
                                + paths
                                    .iter()
                                    .map(|p| p.points.capacity() * size_of::<Point>())
                                    .sum::<usize>()
                        })
                        .sum::<usize>()
            })
            .sum()
    }
}

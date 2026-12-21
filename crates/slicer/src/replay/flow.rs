//! Cross-check the replayed motion directly against geometric paths and
//! material settings. This branch deliberately bypasses Commands, Deposition
//! and FilamentMapping so a shared error in those stages remains visible.
use super::{Blocks, Checks, Gcode, Issue, Replayed, Severity, xyz};
use crate::{BeadShape, ExtrusionSettings, MoveKind, Planning};
use pipeline::{Artifact, Result, Stage};
use std::f64::consts::PI;

#[derive(Default, Hash)]
pub struct FlowAudit {
    pub moves: usize,
    pub deposits: usize,
    pub overhang_walls: usize,
    /// Largest absolute cumulative filament discrepancy in picometres.
    pub max_error_pm: u64,
    /// Maximum geometric demand, in millionths of a cubic mm/s.
    pub peak_flow_micros: u64,
    /// Maximum implied by six-decimal E after rounding.
    pub peak_encoded_flow_micros: u64,
    pub issues: Vec<Issue>,
}

/// Only retain body blocks and their source positions. An edit after
/// the last model command leaves the physical audit reusable.
#[derive(Hash)]
pub(super) struct Body {
    pub(super) blocked: bool,
    pub(super) blocks: Vec<(usize, Artifact<Replayed>)>,
}
pub(super) fn body((code, blocks): &(Artifact<Gcode>, Artifact<Blocks<Replayed>>)) -> Body {
    let mut line = 0;
    let mut motion = Vec::new();
    for block in blocks.iter() {
        if super::section(code, line) == super::Section::Body {
            motion.push((line, block.clone()));
        }
        line += block.samples.len();
    }
    Body {
        blocked: !code.diagnostics.is_empty(),
        blocks: motion,
    }
}

#[derive(Hash)]
struct WallLimits {
    normal: [u32; 2],
    bands: [u32; 4],
    unsupported: u32,
    bridge: u32,
}
#[derive(Hash)]
pub(super) struct Audit {
    shape: BeadShape,
    external: crate::bridge::ExternalFlow,
    material: ExtrusionSettings,
    axes: [u32; 3],
    e_velocity: Option<u32>,
    coordinated_wipe: bool,
    flow_hundredths: u32,
    wall_limits: Option<WallLimits>,
}

impl From<&Planning> for Audit {
    fn from(p: &Planning) -> Self {
        Self {
            shape: p.bead_shape,
            coordinated_wipe: p.coordinated_wipe(),
            external: p.bridges.external_flow(),
            material: p.machine.extrusion,
            axes: p.profile.axes.velocity_mm_s,
            e_velocity: p.profile.controller.map(|c| c.e_velocity_mm_s),
            flow_hundredths: p.machine.speed.max_flow_hundredths,
            wall_limits: p.machine.speed.overhang_wall_mm_s.map(|free| {
                let v = p.machine.speed;
                WallLimits {
                    normal: [v.wall_mm_s, v.inner_wall_mm_s.unwrap_or(v.wall_mm_s)],
                    bands: v.overhang_bands_mm_s,
                    unsupported: free,
                    bridge: v.bridge_mm_s,
                }
            }),
        }
    }
}

impl Stage for Audit {
    type Input = (
        Artifact<(Artifact<crate::fitted::FlowGeometry>, Artifact<Body>)>,
        Artifact<Vec<crate::WallChange>>,
    );
    type Output = FlowAudit;
    const NAME: &'static str = "Check flow";
    const VERSION: u32 = 4;

    fn settings(&self) -> String {
        format!(
            "{:?} bead · XYZ velocity · {:.2} mm³/s · cumulative E",
            self.shape,
            f64::from(self.flow_hundredths) / 100.
        )
    }

    fn run(&self, (model, overhangs): &Self::Input) -> Result<FlowAudit> {
        let (geometry, listing) = &**model;
        let (paths, fits) = &**geometry;
        let mut rows = fits.as_ref().map(crate::fitted::deposits);
        let mut audit = FlowAudit::default();
        if listing.blocked || paths.moves.is_empty() {
            return Ok(audit);
        }
        let mut errors = Checks::default();
        let filament_area = PI * (f64::from(self.material.filament_diameter_um) / 2000.).powi(2);
        let multiplier = f64::from(self.material.multiplier_permille) / 1000.;
        let max_flow = f64::from(self.flow_hundredths) / 100.;
        let mut discrepancy = 0_f64;
        // Find spatial instructions directly from parsed axis words. Do not
        // trust a move-to-line map or the command builder's E-only indices.
        let mut spatial = listing.blocks.iter().flat_map(|(base, block)| {
            block.samples.iter().enumerate().filter_map(move |(j, sample)| {
                let sample = sample
                    .as_ref()
                    .filter(|s| matches!(s.kind, super::SampleKind::Spatial))?;
                let start = if j == 0 {
                    xyz(&block.before)
                } else {
                    block.samples[j - 1].as_ref().and_then(|s| s.xyz_nm)
                };
                Some((base + j, start, sample))
            })
        });
        let mut last = 0;
        let mut walls = overhangs.iter().copied().peekable();
        for (i, (from, m)) in paths.segments().enumerate() {
            let fitted = crate::fitted::dimensions(&mut rows, m, self.shape, self.external)?;
            let Some((line, start, sample)) = spatial.next() else {
                errors.note(last, Severity::Error, "Geometric path missing from replay");
                break;
            };
            last = line;
            let (Some(a), Some(b), Some(e_nm), Some(feed)) =
                (start, sample.xyz_nm, sample.delta_nm, sample.feed_milli)
            else {
                errors.note(
                    line,
                    Severity::Error,
                    "Missing XYZ, E or feed for physical checks",
                );
                continue;
            };
            audit.moves += 1;
            let mut delta = [0.; 3];
            for k in 0..3 {
                let d = i128::from(b[k]) - i128::from(a[k]);
                if d != (i128::from(m.to[k]) - i128::from(from[k])) * 1000 {
                    errors.note(line, Severity::Error, "Displacement differs from geometric path");
                    break;
                }
                delta[k] = d as f64 / 1e6;
            }
            let distance = delta[0].hypot(delta[1]).hypot(delta[2]);
            let speed = feed as f64 / 60_000.;
            if let Some(wall) = walls.next_if(|w| w.index == i) {
                audit.overhang_walls += 1;
                let limit = match (m.kind, &self.wall_limits) {
                    (MoveKind::Wall { depth } | MoveKind::OverhangWall { depth, .. }, Some(v))
                        if m.layer.0 > 0 =>
                    {
                        wall.band.request(
                            v.normal[usize::from(depth > 0)],
                            v.bands,
                            v.unsupported,
                            v.bridge,
                        )
                    }
                    _ => 0,
                };
                if speed > f64::from(limit) + 1e-8 {
                    errors.note(line, Severity::Error, "Overhang wall exceeds its feed limit");
                }
            }
            if distance <= 0. || speed <= 0. {
                errors.note(line, Severity::Error, "Nonpositive path length or feed");
                continue;
            }
            if delta
                .iter()
                .zip(self.axes)
                .any(|(d, cap)| speed * d.abs() / distance > f64::from(cap) + 1e-8)
            {
                errors.note(
                    line,
                    Severity::Error,
                    "Replayed move exceeds an axis velocity limit",
                );
            }
            if m.kind == MoveKind::Travel {
                // Check travel independently verifies the exact wipe range,
                // retraction budget, ordering and recovery.
                if e_nm < 0 && self.coordinated_wipe && delta[2] == 0. {
                    if self.e_velocity.is_some_and(|cap| {
                        speed * e_nm.unsigned_abs() as f64 / 1e6 / distance > f64::from(cap) + 1e-8
                    }) {
                        errors.note(line, Severity::Error, "Wipe exceeds extruder velocity");
                    }
                } else if e_nm != 0 {
                    errors.note(line, Severity::Error, "Unexpected E during travel");
                }
                continue;
            }
            audit.deposits += 1;
            if e_nm <= 0 {
                errors.note(line, Severity::Error, "Geometric deposit has no positive E");
            }
            let w = match (m.kind, self.external) {
                (
                    MoveKind::OverhangWall { nominal_um, .. },
                    crate::bridge::ExternalFlow::Thin(_),
                ) => f64::from(nominal_um),
                _ => m.width_um as f64,
            } / 1000.;
            let h = f64::from(m.height_um) / 1000.;
            let (w, h) = fitted.map_or((w, h), |d| (d.width, d.height));
            let supported = match self.shape {
                BeadShape::Rectangular => w * h,
                BeadShape::Rounded => {
                    let area = (w - h) * h + PI * (h / 2.).powi(2);
                    if fitted.is_some() {
                        f64::from(area as f32)
                    } else {
                        area
                    }
                }
            };
            use crate::{Fill, bridge::ExternalFlow};
            let area = match (m.kind, self.external) {
                (MoveKind::Line(Fill::InternalBridge), _)
                | (
                    MoveKind::Line(Fill::Bridge) | MoveKind::OverhangWall { .. },
                    ExternalFlow::Round,
                ) => {
                    let radius = w / 2.;
                    PI * radius.powi(2)
                }
                (
                    MoveKind::Line(Fill::Bridge) | MoveKind::OverhangWall { .. },
                    ExternalFlow::Thin(flow),
                ) => supported * f64::from(flow) / 1000.,
                _ => supported,
            } * multiplier;
            // Each deposited E is rounded with a carried residual. Even
            // after thousands of moves the total must stay within half a
            // nanometre, allowing for floating-point evaluation order.
            let encoded_volume = e_nm as f64 / 1e6 * filament_area;
            if self
                .e_velocity
                .is_some_and(|cap| e_nm as f64 / 1e6 * speed / distance > f64::from(cap) + 1e-8)
            {
                errors.note(
                    line,
                    Severity::Error,
                    "Replayed extrusion exceeds E velocity limit",
                );
            }
            discrepancy += e_nm as f64 / 1e6 - area * distance / filament_area;
            audit.max_error_pm = audit.max_error_pm.max((discrepancy.abs() * 1e9).round() as u64);
            if discrepancy.abs() > 0.5001e-6 {
                errors.note(
                    line,
                    Severity::Error,
                    "Cumulative E differs from geometric bead volume",
                );
            }
            let flow = area * speed;
            let encoded = encoded_volume * speed / distance;
            audit.peak_flow_micros = audit.peak_flow_micros.max((flow * 1e6).round() as u64);
            audit.peak_encoded_flow_micros =
                audit.peak_encoded_flow_micros.max((encoded * 1e6).round() as u64);
            if flow > max_flow + 1e-8 || encoded > max_flow + 1e-8 {
                errors.note(
                    line,
                    Severity::Error,
                    "Replayed move exceeds the volumetric flow limit",
                );
            }
        }
        if rows.is_some_and(|mut rows| rows.next().is_some()) {
            errors.note(
                last,
                Severity::Error,
                "Geometric extrusion fits exceed replayed paths",
            );
        }
        if let Some((line, _, _)) = spatial.next() {
            errors.note(
                line,
                Severity::Error,
                "Extra spatial motion outside the geometric plan",
            );
        }
        audit.issues = errors.issues;
        Ok(audit)
    }
    fn bytes(a: &FlowAudit) -> usize {
        size_of::<FlowAudit>()
            + a.issues.capacity() * size_of::<Issue>()
            + a.issues.iter().map(|i| i.message.capacity()).sum::<usize>()
    }
}

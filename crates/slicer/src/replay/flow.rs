//! Cross-check the replayed motion directly against geometric paths and
//! material settings. This branch deliberately bypasses Commands, Deposition
//! and FilamentMapping so a shared error in those stages remains visible.
//!
//! Studio's strands have volumes of their own, which Deposition reads as well. So they are
//! not trusted either: the cross-section has to be that of the width and height, the volume
//! that of the cross-section along the replayed lines and arcs, and the E of the text that of
//! the volume.
use super::{Checks, Issue, SampleKind, Severity, body::Body};
use crate::{BeadShape, ExtrusionSettings, MoveKind, Planning, Speed};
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
    /// Maximum that the text of E and of the ways proves, whatever was rounded.
    pub peak_encoded_flow_micros: u64,
    pub issues: Vec<Issue>,
}

#[derive(Hash)]
struct WallLimits {
    outer: Speed,
    inner: crate::OwnSpeed,
    bands: [Speed; 4],
    unsupported: Speed,
    bridge: Speed,
}

/// What the text rounds, in millimetres: the ends of a line to a micrometre, and E.
const LINE_ROUNDING: f64 = 2e-3;
const E_ROUNDING: f64 = 0.5001e-5;
/// An arc has a rounded centre as well, around which it can turn once.
const ARC_ROUNDING: f64 = 1e-2;
/// `DEFAULT_ARC_LENGTH_PERCENT_TOLERANCE`: how much longer or shorter an arc is than its points.
const ARC_SHARE: f64 = 0.05;

/// A line of the text in Studio's order. Only the end of an arc is rounded, not each part.
#[derive(Default)]
struct Written {
    length: f64,
    /// In millimetres of filament.
    e: f64,
    /// What the paths say, in mm³.
    volume: f64,
    /// Their cross-section along the text.
    bead: f64,
    thickest: f64,
    /// What rounding can make of the length.
    slack: f64,
}

#[derive(Hash)]
pub(super) struct Audit {
    shape: BeadShape,
    external: crate::bridge::ExternalFlow,
    material: ExtrusionSettings,
    axes: [u32; 3],
    e_velocity: Option<u32>,
    coordinated_wipe: bool,
    max_flow_milli: u32,
    wall_limits: Option<WallLimits>,
    /// How far the parts of arcs can be from them, in micrometres, if they are lines in the text.
    bends_um: Option<u32>,
}

impl Audit {
    /// With `native`, the strands are Studio's, and with `arcs` the text has its arcs.
    pub(super) fn new(p: &Planning, native: bool, arcs: bool) -> Self {
        Self {
            shape: p.bead_shape,
            coordinated_wipe: p.coordinated_wipe(),
            external: p.bridges.external_flow(),
            material: p.machine.extrusion,
            axes: p.profile.axes.velocity_mm_s,
            e_velocity: p.profile.controller.map(|c| c.e_velocity_mm_s),
            max_flow_milli: p.machine.speed.max_flow_milli,
            wall_limits: p.machine.speed.overhang_wall_mm_s.map(|free| {
                let v = p.machine.speed;
                WallLimits {
                    outer: v.wall_mm_s,
                    inner: v.inner_wall_mm_s,
                    bands: v.overhang_bands_mm_s,
                    unsupported: free,
                    bridge: v.bridge_mm_s,
                }
            }),
            bends_um: (native && !arcs).then(|| super::body::fit_um(p.wall_resolution.max_deviation_um)),
        }
    }
}

const E_VELOCITY: &str = "Replayed extrusion exceeds E velocity limit";
const WRONG_VOLUME: &str = "Volume differs from the length and cross-section of its path";
const WRONG_E: &str = "Cumulative E differs from geometric bead volume";
const FLOW: &str = "Replayed move exceeds the volumetric flow limit";

impl Stage for Audit {
    type Input = (
        Artifact<(Artifact<crate::fitted::FlowGeometry>, Artifact<Body>)>,
        Artifact<Vec<crate::WallChange>>,
    );
    type Output = FlowAudit;
    const NAME: &'static str = "Check flow";
    const VERSION: u32 = 6;

    fn settings(&self) -> String {
        format!(
            "{:?} bead · XYZ velocity · {:.2} mm³/s · cumulative E",
            self.shape,
            f64::from(self.max_flow_milli) / 1000.
        )
    }

    fn run(&self, (model, overhangs): &Self::Input) -> Result<FlowAudit> {
        let (geometry, listing) = &**model;
        let (paths, fits) = &**geometry;
        let mut sections = crate::fitted::Sections::new(fits);
        let mut audit = FlowAudit::default();
        if listing.blocked || paths.moves.is_empty() {
            return Ok(audit);
        }
        let exact_paths = matches!(**fits, Some(crate::fitted::Fits::Exact(_)));
        let mut errors = Checks::default();
        let filament_area = PI * (f64::from(self.material.filament_diameter_nm) / 2e6).powi(2);
        let multiplier = self.material.multiplier();
        let max_flow = f64::from(self.max_flow_milli) / 1000.;
        let mut discrepancy = 0_f64;
        // Find spatial instructions directly from parsed axis words. Do not
        // trust a move-to-line map or the command builder's E-only indices.
        let mut spatial = listing.actions().filter(|a| match a.sample.kind {
            SampleKind::Spatial | SampleKind::Faint => true,
            // Studio has lines that are too short for their decimals.
            SampleKind::Still => !exact_paths,
            _ => false,
        });
        let mut written = Written::default();
        let mut last = 0;
        let mut walls = overhangs.iter().copied().peekable();
        for (i, (from, m)) in paths.segments().enumerate() {
            let (fitted, exact) = match sections.next(m, self.shape, self.external)? {
                crate::fitted::Section::Bead(fitted) => (fitted, None),
                crate::fitted::Section::Exact(strand) => (None, Some(strand)),
            };
            let Some(action) = spatial.next() else {
                errors.note(last, Severity::Error, "Geometric path missing from replay");
                break;
            };
            let (line, sample) = (action.line, action.sample);
            last = line;
            let (Some(a), Some(b), Some(e_nm), Some(feed)) =
                (action.from, sample.xyz_nm, sample.delta_nm, sample.feed_milli)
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
                        // The flow of a wall without a speed of its own is checked below.
                        let normal = match depth {
                            0 => v.outer.mm_s(),
                            _ => Some(v.inner.or(v.outer)).filter(|&v| v > 0.).unwrap_or(f64::INFINITY),
                        };
                        wall.band.request(normal, v.bands, v.unsupported, v.bridge)
                    }
                    _ => 0.,
                };
                if speed > limit + 1e-8 {
                    errors.note(line, Severity::Error, "Overhang wall exceeds its feed limit");
                }
            }
            if distance <= 0. || speed <= 0. {
                errors.note(line, Severity::Error, "Nonpositive path length or feed");
                continue;
            }
            // Studio leaves the limits of the axes to the printer too.
            if !exact_paths
                && delta.iter().zip(self.axes).any(|(d, cap)| speed * d.abs() / distance > f64::from(cap) + 1e-8)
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
                    // Studio leaves it to the printer to slow down for the filament.
                    let limit = self.e_velocity.filter(|_| !exact_paths);
                    if limit.is_some_and(|cap| {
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
            // Whether so little filament is right follows from the volume.
            let faint = exact.is_some() && matches!(sample.kind, SampleKind::Faint);
            if e_nm <= 0 && !faint {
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
            };
            // Widths and heights of exact paths are rounded to a micrometre.
            if exact.is_some_and(|strand| (strand.mm3_per_mm - area).abs() > 1e-3 * w.max(h)) {
                errors.note(line, Severity::Error, "Material differs from the width and height of its path");
            }
            let Some(strand) = exact else {
                let flow = area * multiplier * speed;
                let encoded = e_nm as f64 / 1e6 * filament_area * speed / distance;
                if self.e_velocity.is_some_and(|cap| encoded / filament_area > f64::from(cap) + 1e-8) {
                    errors.note(line, Severity::Error, E_VELOCITY);
                }
                // Each deposited E is rounded with a carried residual. Even
                // after thousands of moves the total must stay within half a
                // nanometre, allowing for floating-point evaluation order.
                discrepancy += e_nm as f64 / 1e6 - area * distance * multiplier / filament_area;
                audit.max_error_pm = audit.max_error_pm.max((discrepancy.abs() * 1e9).round() as u64);
                if discrepancy.abs() > 0.5001e-6 {
                    errors.note(line, Severity::Error, WRONG_E);
                }
                audit.peak_flow_micros = audit.peak_flow_micros.max((flow * 1e6).round() as u64);
                audit.peak_encoded_flow_micros =
                    audit.peak_encoded_flow_micros.max((encoded * 1e6).round() as u64);
                if flow > max_flow + 1e-8 || encoded > max_flow + 1e-8 {
                    errors.note(line, Severity::Error, FLOW);
                }
                continue;
            };
            // Studio limits the flow before the ratio of the filament, and leaves out a feed in
            // the same whole mm/min as the last.
            let flow = strand.mm3_per_mm * speed;
            let slack = strand.mm3_per_mm / 60.;
            audit.peak_flow_micros = audit.peak_flow_micros.max((flow * 1e6).round() as u64);
            if flow > max_flow + slack {
                errors.note(line, Severity::Error, FLOW);
            }
            let length = action.along_nm.map_or(distance, |nm| nm as f64 / 1e6);
            written.length += length;
            written.e += e_nm as f64 / 1e6;
            written.volume += strand.volume_mm3;
            written.bead += strand.mm3_per_mm * length;
            written.thickest = written.thickest.max(strand.mm3_per_mm);
            written.slack = match (action.along_nm, self.bends_um) {
                (Some(_), _) => ARC_ROUNDING,
                (None, None) => LINE_ROUNDING,
                // An arc is at most this much longer than a line that is twice as far from it as
                // their points.
                (None, Some(um)) => LINE_ROUNDING + PI * f64::from(2 * um) / 1000. + ARC_SHARE * length,
            };
            if action.open {
                continue;
            }
            let Written { length, e, volume, bead, thickest, slack: rounded } = std::mem::take(&mut written);
            if (volume - bead).abs() > thickest * rounded {
                errors.note(line, Severity::Error, WRONG_VOLUME);
            }
            let error = (e - volume * multiplier / filament_area).abs();
            audit.max_error_pm = audit.max_error_pm.max((error * 1e9).round() as u64);
            if error > E_ROUNDING {
                errors.note(line, Severity::Error, WRONG_E);
            }
            // What the filament moves at the least, since short lines are mostly rounding.
            let filament = (e - E_ROUNDING).max(0.) * speed / (length + rounded);
            let encoded = filament * filament_area;
            audit.peak_encoded_flow_micros =
                audit.peak_encoded_flow_micros.max((encoded * 1e6).round() as u64);
            if self.e_velocity.is_some_and(|cap| filament > f64::from(cap) + 1e-8) {
                errors.note(line, Severity::Error, E_VELOCITY);
            }
            if encoded > (max_flow + slack) * multiplier {
                errors.note(line, Severity::Error, FLOW);
            }
        }
        if !sections.is_finished() {
            errors.note(
                last,
                Severity::Error,
                "Geometric extrusion fits exceed replayed paths",
            );
        }
        if let Some(extra) = spatial.next() {
            errors.note(
                extra.line,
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

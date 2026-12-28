//! Cross-check the replayed motion directly against geometric paths and
//! material settings. This branch deliberately bypasses Commands, Deposition
//! and FilamentMapping so a shared error in those stages remains visible.
//!
//! Studio's strands have volumes of their own, which Deposition reads as well. So they are
//! not trusted either: the cross-section has to be that of the width and height, the volume
//! that of the cross-section along the replayed lines and arcs, and the E of the text that of
//! the volume. How fast walls print over air follows from their overhang and the settings.
use super::{Checks, Issue, SampleKind, Severity, body::Body};
use crate::native::Strand;
use crate::{
    BeadShape, Branch, ExtrusionSettings, Fill, Move, MoveKind, OwnSpeed, Planning, Speed,
};
use pipeline::{Artifact, Result, Stage};
use std::f64::consts::PI;
use std::ops::RangeInclusive;
use studio::extrusion::Role;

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

/// How fast walls may print over air.
#[derive(Hash)]
struct WallLimits {
    bridge: Speed,
    slowdown: Option<Slowdown>,
}

/// The speeds of walls by how much of them is over air.
#[derive(Hash)]
struct Slowdown {
    outer: Speed,
    inner: OwnSpeed,
    bands: [Speed; 4],
    unsupported: Speed,
}

/// Studio leaves out a feed in the same whole mm/min as the last, and rounds one that it slows
/// down for the cooling to a whole number. In mm/s.
const FEED_STEP: f64 = 1.5 / 60.;

impl WallLimits {
    /// The most that `GCode::get_path_speed()` allows, in mm/s, if the speed is not left to the
    /// flow. Studio prints slower for the cooling, on small loops, and where the speed rises
    /// gradually from a slower path, but never faster.
    fn of(&self, strand: &Strand) -> Option<f64> {
        let limit = match (&self.slowdown, strand.role) {
            (Some(slow), Role::OverhangPerimeter) if strand.overhang_degree == 5. => slow.unsupported.mm_s(),
            // A straight one that lands on both sides is a bridge.
            (_, Role::OverhangPerimeter) => self.bridge.mm_s(),
            (Some(slow), role) => slow.partly(role, strand.overhang_degree),
            (None, _) => 0.,
        };
        (limit > 0.).then_some(limit)
    }
}

impl Slowdown {
    /// `get_overhang_degree_corr_speed()`: the speeds are those at whole degrees, starting with
    /// a wall that lies on the layer below. One of zero is that of any wall. They change
    /// gradually up to the fourth.
    fn partly(&self, role: Role, degree: f64) -> f64 {
        let normal = if role == Role::Perimeter { self.inner.or(self.outer) } else { self.outer.mm_s() };
        let at = |degree: usize| {
            let own = match degree {
                0 => 0.,
                1..=4 => self.bands[degree - 1].mm_s(),
                _ => self.unsupported.mm_s(),
            };
            if own > 0. { own } else { normal }
        };
        let whole = degree as usize;
        let share = if whole < 4 { degree.fract() } else { 0. };
        at(whole) + (at(whole + 1) - at(whole)) * share
    }
}

/// What the text rounds, in millimetres: the ends of a line to a micrometre, and E.
const LINE_ROUNDING: f64 = 2e-3;
const E_ROUNDING: f64 = 0.5001e-5;
/// An arc has a rounded centre as well, around which it can turn once.
const ARC_ROUNDING: f64 = 1e-2;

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

/// What the settings of an object make its bridges of, for paths that bring their own volume.
#[derive(Hash)]
pub(super) struct Bridges {
    object: mesh::ObjectId,
    nozzle_um: u32,
    flow_permille: u32,
    /// Also those over air are threads as wide as the nozzle.
    thick: bool,
    /// Solid infill and inner walls, whose lines the others start from.
    widths_um: [u32; 2],
    /// The speed of the first layer, if bridges are higher than their layer.
    on_bed: Option<Speed>,
}

/// The section of a bridge, in millimetres.
struct Span {
    /// None for a thread, which is round.
    height: Option<f64>,
    widths: RangeInclusive<f64>,
}

impl Bridges {
    fn new(planning: &Planning, branch: &Branch) -> Self {
        let own = branch.overrides.planning(*planning, true);
        Self {
            object: branch.id,
            nozzle_um: own.bridges.nozzle_um,
            flow_permille: own.bridges.flow_permille,
            thick: own.bridges.thick_external,
            widths_um: [own.widths.solid_um, own.widths.inner_um],
            on_bed: own.machine.speed.first_layer_mm_s.filter(|_| Self::are_high(own.bridges)),
        }
    }

    /// Those over air can be higher than their layer, and then touch the bed from above the first.
    pub(super) const fn are_high(own: crate::BridgeSettings) -> bool {
        own.thick_external || own.flow_permille > 1000
    }

    /// `path_touches_bed()`: Studio gives a wall the speed of the first layer wherever its line
    /// reaches down to the bed.
    fn speed_on_bed(&self, m: &Move, role: Role) -> Option<f64> {
        let speed = self.on_bed?;
        let Span { height, widths } = self.span(m, role)?;
        let height = height.unwrap_or(*widths.start());
        (m.to[2] as f64 / 1000. - height <= 1e-4).then(|| speed.mm_s())
    }

    /// `LayerRegion::bridging_flow()`. None for lines that are no bridges.
    fn span(&self, m: &Move, role: Role) -> Option<Span> {
        let wall = match role {
            Role::OverhangPerimeter => true,
            Role::BridgeInfill => false,
            _ => return None,
        };
        let mm = |um: u32| f64::from(um) / 1000.;
        let ratio = f64::from(self.flow_permille) / 1000.;
        let (width, distance, height) = if self.thick || m.kind == MoveKind::Line(Fill::InternalBridge) {
            let thread = mm(self.nozzle_um) * ratio.sqrt();
            (thread, thread + 0.05, None)
        } else {
            // The corners of a line are quarters of circles.
            let (width, height) = (mm(self.widths_um[usize::from(wall)]), mm(m.height_um));
            let corners = |height: f64| height * (1. - PI / 4.);
            let distance = width - corners(height);
            let less = distance * (1. - ratio);
            let (width, distance, height) = if (less * height).abs() <= 1e-4 {
                (width, distance, height)
            } else if ratio > 1. {
                (distance + corners(height * ratio), distance, height * ratio)
            } else if width - less > height {
                (width - less, distance - less, height)
            } else {
                // Studio takes the radius of such a line for its width.
                let size = (distance * ratio * height / PI).sqrt();
                (size, distance, size)
            };
            (width, distance, Some(height))
        };
        // Whole lines fill an area if each gets wider by up to a fifth of their distance.
        let widest = if wall { width } else { width + 0.2 * distance };
        Some(Span { height, widths: width..=widest })
    }
}

#[derive(Hash)]
pub(super) struct Audit {
    shape: BeadShape,
    external: crate::bridge::ExternalFlow,
    /// Of each object that has exact paths.
    bridges: Vec<Bridges>,
    material: ExtrusionSettings,
    axes: [u32; 3],
    e_velocity: Option<u32>,
    coordinated_wipe: bool,
    max_flow_milli: u32,
    wall_limits: Option<WallLimits>,
}

impl Audit {
    /// With `native`, the strands are Studio's.
    pub(super) fn new(p: &Planning, native: bool, branches: &[Branch]) -> Self {
        let exact = branches.iter().filter(|branch| branch.is_native());
        let v = p.machine.speed;
        let slowdown = v.overhang_wall_mm_s.map(|unsupported| Slowdown {
            outer: v.wall_mm_s,
            inner: v.inner_wall_mm_s,
            bands: v.overhang_bands_mm_s,
            unsupported,
        });
        let limits = native || slowdown.is_some();
        Self {
            bridges: exact.map(|branch| Bridges::new(p, branch)).collect(),
            shape: p.bead_shape,
            coordinated_wipe: p.coordinated_wipe(),
            external: p.bridges.external_flow(),
            material: p.machine.extrusion,
            axes: p.profile.axes.velocity_mm_s,
            e_velocity: p.profile.controller.map(|c| c.e_velocity_mm_s),
            max_flow_milli: p.machine.speed.max_flow_milli,
            wall_limits: limits.then_some(WallLimits { bridge: v.bridge_mm_s, slowdown }),
        }
    }
}

const OVERHANG_FEED: &str = "Overhang wall exceeds its feed limit";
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
    const VERSION: u32 = 9;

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
        if listing.blocked() || paths.moves.is_empty() {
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
                let limits = self.wall_limits.as_ref();
                let limit = match (m.kind, limits.and_then(|v| Some((v.bridge, v.slowdown.as_ref()?)))) {
                    (MoveKind::Wall { depth } | MoveKind::OverhangWall { depth, .. }, Some((bridge, v)))
                        if m.layer.0 > 0 =>
                    {
                        // The flow of a wall without a speed of its own is checked below.
                        let normal = match depth {
                            0 => v.outer.mm_s(),
                            _ => Some(v.inner.or(v.outer)).filter(|&v| v > 0.).unwrap_or(f64::INFINITY),
                        };
                        wall.band.request(normal, v.bands, v.unsupported, bridge)
                    }
                    _ => 0.,
                };
                if speed > limit + 1e-8 {
                    errors.note(line, Severity::Error, OVERHANG_FEED);
                }
            }
            let own = self.bridges.iter().find(|bridges| exact.is_some() && bridges.object == m.object);
            if let (Some(strand), Some(limits)) = (exact.filter(Strand::is_overhang), &self.wall_limits) {
                audit.overhang_walls += 1;
                let on_bed = own.and_then(|bridges| bridges.speed_on_bed(m, strand.role));
                // The flow of the others is checked below.
                if on_bed.or(limits.of(&strand)).is_some_and(|limit| speed > limit + FEED_STEP) {
                    errors.note(line, Severity::Error, OVERHANG_FEED);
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
            let bridge = own.zip(exact).and_then(|(own, strand)| own.span(m, strand.role));
            // Widths of exact paths are rounded to a micrometre.
            if bridge.as_ref().is_some_and(|Span { widths, .. }| {
                w < widths.start() - 1e-3 || w > widths.end() + 1e-3
            }) {
                errors.note(line, Severity::Error, "Bridge is not as wide as its settings say");
            }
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
            use crate::bridge::ExternalFlow;
            let area = match (m.kind, self.external) {
                _ if let Some(Span { height, .. }) = bridge => {
                    let height = height.unwrap_or(w);
                    (w - height) * height + PI * (height / 2.).powi(2)
                }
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
            let (length, rounded) = match action.along_nm {
                Some(nm) => (nm as f64 / 1e6, ARC_ROUNDING),
                None => (distance, LINE_ROUNDING),
            };
            written.length += length;
            written.e += e_nm as f64 / 1e6;
            written.volume += strand.volume_mm3;
            written.bead += strand.mm3_per_mm * length;
            written.thickest = written.thickest.max(strand.mm3_per_mm);
            written.slack = rounded;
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
            // What the bead needs, and what the filament moves at the least by the text alone, where
            // short lines are mostly rounding.
            let flow = thickest * speed;
            let filament = (e - E_ROUNDING).max(0.) * speed / (length + rounded);
            let encoded = filament * filament_area;
            audit.peak_flow_micros = audit.peak_flow_micros.max((flow * 1e6).round() as u64);
            audit.peak_encoded_flow_micros =
                audit.peak_encoded_flow_micros.max((encoded * 1e6).round() as u64);
            let fastest = filament.max(flow / filament_area);
            if self.e_velocity.is_some_and(|cap| fastest > f64::from(cap) + 1e-8) {
                errors.note(line, Severity::Error, E_VELOCITY);
            }
            // Studio limits the flow before the ratio of the filament, and leaves out a feed in
            // the same whole mm/min as the last.
            let slack = thickest / 60.;
            if flow > max_flow + slack || encoded > (max_flow + slack) * multiplier {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The check has formulas of its own. They have to agree with those of the paths, or it would
    /// refuse good prints.
    #[test]
    fn bridges_have_the_sections_of_studio() {
        let line = |fill| Move {
            to: [0; 3],
            kind: MoveKind::Line(fill),
            width_um: 0,
            height_um: 200,
            object: mesh::ObjectId(1),
            layer: crate::LayerId(3),
        };
        let area = |width: f64, height: f64| (width - height) * height + PI * (height / 2.).powi(2);
        for flow_permille in [100, 400, 700, 950, 1000, 1001, 1200, 2000] {
            let ratio = f64::from(flow_permille) / 1000.;
            for thick in [false, true] {
                let (object, widths_um) = (mesh::ObjectId(1), [420, 450]);
                let bridges = Bridges { object, nozzle_um: 400, flow_permille, thick, widths_um, on_bed: None };
                let thread = studio::Flow::bridging(ratio.sqrt() as f32 * 0.4, 0.4);
                let over_air = |width| match thick {
                    true => thread,
                    false => studio::Flow::new(width, 0.2, 0.4).with_ratio(ratio),
                };
                for (fill, role, flow) in [
                    (Fill::Bridge, Role::BridgeInfill, over_air(0.42)),
                    (Fill::InternalBridge, Role::BridgeInfill, thread),
                    (Fill::ThinWall, Role::OverhangPerimeter, over_air(0.45)),
                ] {
                    let what = format!("{fill:?} with {ratio}, thick: {thick}");
                    let Span { height, widths } = bridges.span(&line(fill), role).unwrap();
                    let (width, spacing) = (f64::from(flow.width), f64::from(flow.spacing));
                    assert!((widths.start() - width).abs() < 1e-6, "{what}");
                    let widest = if role == Role::BridgeInfill { width + 0.2 * spacing } else { width };
                    assert!((widths.end() - widest).abs() < 1e-6, "{what}");
                    // Studio makes a line higher or narrower only from some difference on.
                    let material = area(width, height.unwrap_or(width));
                    assert!((material - flow.mm3_per_mm()).abs() < 1e-6, "{what}");
                }
                assert!(bridges.span(&line(Fill::Solid), Role::SolidInfill).is_none());
            }
        }
    }
}

//! Conservative diagnostics in plate coordinates. Invalid paths remain
//! inspectable. No repairs or changes to the execution order are made here.
pub(crate) mod area;
pub(crate) mod clearance;
pub(crate) mod islands;
mod landings;
use crate::{MoveKind, Planning, Position, PrintPlan, Sequence, ToolheadClearance};
pub use area::PrintArea;
pub use islands::{IslandAudit, MeshAudit, SupportBranch, SupportSettings};
pub(crate) use landings::CheckLandings;
pub use landings::LandingAudit;
use clipper6::Polygon;
use mesh::{ObjectId, Plate};
use pipeline::{Artifact, Result, Stage};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum WarningKind {
    ObjectOutside(Axis),
    ExtrusionOutside(Axis),
    TravelOutside(Axis),
    OutsidePrintableArea,
    ExcludedArea,
    OutsideToolReach,
    ParkOutside,
    UnsupportedBridge,
    InvalidSurface,
    UnbalancedShell,
    UnslicedShell,
    MissingIsland,
    DetachedIsland,
    Cantilever,
    Toolhead { obstacle: ObjectId },
    Gantry { obstacle: ObjectId },
}
impl WarningKind {
    /// Whether it only informs. Studio also ends lines of bridges beyond their support.
    #[must_use]
    pub const fn permits_export(self) -> bool {
        matches!(self, Self::UnsupportedBridge)
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct Warning {
    pub kind: WarningKind,
    pub object: ObjectId,
    /// First offending segment. A mesh-only warning has no move index.
    pub first_move: Option<usize>,
    /// Object-local layer for geometry without a corresponding move.
    pub first_layer: Option<crate::LayerId>,
    pub occurrences: usize,
}

#[derive(Default, Debug, Hash, PartialEq, Eq)]
pub struct Validation {
    pub warnings: Vec<Warning>,
}

#[derive(Clone, Copy, Hash)]
struct Bounds {
    low: Position,
    high: Position,
}
impl Bounds {
    fn segment(from: Position, to: Position, width: i64, height: u32) -> Self {
        let half = (width + 1) / 2;
        let below = [half, half, height as i64];
        let above = [half, half, 0];
        Self {
            low: std::array::from_fn(|i| from[i].min(to[i]) - below[i]),
            high: std::array::from_fn(|i| from[i].max(to[i]) + above[i]),
        }
    }

    fn extend(&mut self, other: Self) {
        for i in 0..3 {
            self.low[i] = self.low[i].min(other.low[i]);
            self.high[i] = self.high[i].max(other.high[i]);
        }
    }

    /// Intersect the actual swept nozzle segment with an expanded object
    /// box. Departure at the just-finished top surface is permitted.
    fn intersects(&self, from: Position, to: Position, radius: i64) -> bool {
        if from[2].min(to[2]) >= self.high[2] {
            return false;
        }
        let (mut enter, mut exit) = (0_f64, 1_f64);
        for i in 0..2 {
            let lo = self.low[i] - radius;
            let hi = self.high[i] + radius;
            if from[i].max(to[i]) < lo || from[i].min(to[i]) > hi {
                return false;
            }
            if from[i] != to[i] {
                let t = |p: i64| (p - from[i]) as f64 / (to[i] - from[i]) as f64;
                enter = enter.max(t(lo).min(t(hi)));
                exit = exit.min(t(lo).max(t(hi)));
            }
        }
        let z = |t: f64| from[2] as f64 + (to[2] - from[2]) as f64 * t;
        enter <= exit && z(enter).min(z(exit)) < self.high[2] as f64
    }
}

#[derive(Hash)]
pub(crate) struct Validate {
    size: Position,
    area: PrintArea,
    park_lift_um: u32,
    objects: Vec<(ObjectId, Bounds)>,
    clearance: Option<(ToolheadClearance, clearance::Rule)>,
    support_check: Option<SupportSettings>,
}

impl Validate {
    pub fn new(plate: &Plate, planning: Planning, area: PrintArea) -> Self {
        let um = |mm: f32| (mm as f64 * 1000.).round() as i64;
        let objects: Vec<_> = plate
            .objects()
            .iter()
            .filter(|o| o.visible)
            .map(|o| {
                let b = o.world_bounds();
                (
                    o.id,
                    Bounds {
                        low: b.min.map(um),
                        high: b.max.map(um),
                    },
                )
            })
            .collect();
        let [x, y] = plate.bed_size.map(|mm| if mm.is_finite() { um(mm) } else { 0 });
        Self {
            area,
            support_check: planning.support_check,
            park_lift_um: planning.job.lifecycle.park_lift_um,
            size: [x, y, planning.profile.build_height_um as i64],
            clearance: (planning.sequence == Sequence::ByObject && objects.len() > 1).then(|| {
                let clearance = planning.profile.clearance;
                let visible = plate.objects().iter().filter(|o| o.visible);
                (clearance, clearance::Rule::new(visible, clearance))
            }),
            objects,
        }
    }

    /// Whether it needs the outlines of the objects.
    pub fn one_by_one(&self) -> bool {
        self.clearance.is_some()
    }
}

impl Stage for Validate {
    type Input = (
        Artifact<(Artifact<PrintPlan>, Artifact<LandingAudit>)>,
        Artifact<(Artifact<Vec<Artifact<islands::Results>>>, Artifact<Vec<Artifact<Polygon>>>)>,
    );
    type Output = Validation;
    const NAME: &'static str = "Validation";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        let [x, y, z] = self.size.map(|v| v as f64 / 1000.);
        let mut text = format!("{x} × {y} × {z} mm · part, bead and travel bounds");
        if !self.area.printable.is_empty() {
            text.push_str(" · bed polygon");
        }
        if !self.area.excluded.is_empty() {
            text.push_str(&format!(" · {} keep-out(s)", self.area.excluded.len()));
        }
        if !self.area.reach.is_empty() || self.area.reach_height_um.is_some() {
            text.push_str(" · tool reach");
        }
        if let Some(settings) = self.support_check {
            text.push_str(&format!(
                " · max cantilever {:.2} mm",
                settings.max_cantilever_um as f64 / 1000.
            ));
        }
        if let Some((c, _)) = &self.clearance {
            let mm = |um: u32| f64::from(um) / 1000.;
            text.push_str(&format!(
                " · head ±{} mm · gantry {} mm · lid {} mm",
                mm(c.radius_um),
                mm(c.gantry_height_um),
                mm(c.lid_height_um)
            ));
        }
        text
    }
    fn run(&self, (motion, objects): &Self::Input) -> Result<Validation> {
        let (print, landings) = &**motion;
        let (support, outlines) = &**objects;
        if self.size.iter().any(|&v| v <= 0) {
            return Err("Build volume dimensions must be finite and positive".into());
        }
        let mut warnings = Vec::new();
        // One link to the first offending move per object and cause. Keep
        // counts without producing a UI row per segment on a large plate.
        let mut indices = HashMap::new();
        let mut record = |object, kind, first_move, first_layer, count| {
            let index = *indices.entry((object, kind)).or_insert_with(|| {
                warnings.push(Warning {
                    object,
                    kind,
                    first_move,
                    first_layer,
                    occurrences: 0,
                });
                warnings.len() - 1
            });
            warnings[index].occurrences += count;
        };
        if let Some(settings) = self.support_check {
            if support.len() != self.objects.len() {
                return Err("Missing object support checks".into());
            }
            for (&(object, _), audit) in self.objects.iter().zip(support.iter()) {
                settings.warnings(audit, |kind, layer, n| record(object, kind, None, layer, n));
            }
        }
        let mut warn = |object, kind, first_move| record(object, kind, first_move, None, 1);
        for &i in &landings.unsupported_moves {
            warn(print.moves[i].object, WarningKind::UnsupportedBridge, Some(i));
        }
        let axes = [Axis::X, Axis::Y, Axis::Z];
        let mut bounds: HashMap<_, _> = self.objects.iter().copied().collect();
        let mut completed = Vec::new();
        // The object that is being printed, and how high it is so far.
        let mut current = None;
        let mut top = 0;
        for (i, (from, m)) in print.segments().enumerate() {
            let travel = m.kind == MoveKind::Travel;
            let b = Bounds::segment(from, m.to, m.width_um, m.height_um);
            for (j, axis) in axes.into_iter().enumerate() {
                if b.low[j] < 0 || b.high[j] > self.size[j] {
                    let kind = if travel {
                        WarningKind::TravelOutside(axis)
                    } else {
                        WarningKind::ExtrusionOutside(axis)
                    };
                    warn(m.object, kind, Some(i));
                }
            }
            let violates =
                |ring: &crate::Ring, excluded| area::violates(ring, from, m.to, m.width_um, excluded);
            if violates(&self.area.printable, false) {
                warn(m.object, WarningKind::OutsidePrintableArea, Some(i));
            }
            if self.area.excluded.iter().any(|r| violates(r, true)) {
                warn(m.object, WarningKind::ExcludedArea, Some(i));
            }
            if violates(&self.area.reach, false)
                || self
                    .area
                    .reach_height_um
                    .is_some_and(|h| b.high[2] > i64::from(h))
            {
                warn(m.object, WarningKind::OutsideToolReach, Some(i));
            }
            if let Some((c, _)) = &self.clearance {
                // Travel belongs to its destination. The previous part is
                // already an obstacle during the first connecting move.
                if current != Some(m.object) {
                    if let Some(id) = current {
                        // The model may end above the last layer, with nothing there. Studio takes
                        // its height for the rods all the same.
                        let mut part = bounds[&id];
                        let height = part.high[2];
                        part.high[2] = top;
                        completed.push((id, part, height));
                    }
                    current = Some(m.object);
                    top = 0;
                }
                // On an extrusion the bead occupies the height below the
                // nozzle. Include it even when both parts are one layer tall.
                let mut low_from = from;
                let mut low_to = m.to;
                low_from[2] -= i64::from(m.height_um);
                low_to[2] -= i64::from(m.height_um);
                for &(obstacle, part, height) in &completed {
                    // For the rods Studio leaves out that the nozzle is a layer above the bed.
                    if low_from[2].min(low_to[2]) + i64::from(c.gantry_height_um) < height {
                        warn(m.object, WarningKind::Gantry { obstacle }, Some(i));
                    }
                    if part.intersects(low_from, low_to, c.radius_um as i64) {
                        warn(m.object, WarningKind::Toolhead { obstacle }, Some(i));
                    }
                }
                if !travel {
                    top = top.max(b.high[2]);
                    bounds
                        .get_mut(&m.object)
                        .ok_or("Unknown object in print plan")?
                        .extend(b);
                }
            }
        }
        if let Some(last) = print.moves.last()
            && self.park_lift_um > 0
        {
            let z = last.to[2] + i64::from(self.park_lift_um);
            if z > self.size[2] || self.area.reach_height_um.is_some_and(|h| z > i64::from(h)) {
                warn(last.object, WarningKind::ParkOutside, None);
            }
        }
        for &(id, b) in &self.objects {
            for (i, axis) in axes.into_iter().enumerate() {
                if b.low[i] < 0 || b.high[i] > self.size[i] {
                    warn(id, WarningKind::ObjectOutside(axis), None);
                }
            }
        }
        // Studio slices none of these, also where the paths leave more room than the models do, or
        // the lid is lower than the rods.
        if let Some((_, rule)) = &self.clearance {
            for (object, kind) in rule.warnings(outlines, &self.area.excluded)? {
                if !warnings.iter().any(|w| w.object == object && w.kind == kind) {
                    warnings.push(Warning { kind, object, first_move: None, first_layer: None, occurrences: 1 });
                }
            }
        }
        Ok(Validation { warnings })
    }
    fn bytes(p: &Validation) -> usize {
        p.warnings.capacity() * size_of::<Warning>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swept_segment_checks_the_crossing_including_its_height() {
        let part = Bounds {
            low: [1000, 1000, 0],
            high: [2000, 2000, 2000],
        };
        // Both endpoints are outside. Only the toolhead reaches the part.
        assert!(part.intersects([0, 800, 900], [3000, 800, 900], 250));
        assert!(!part.intersects([0, 800, 900], [3000, 800, 900], 100));
        // A diagonal can have overlapping bounds and still miss the part.
        assert!(!part.intersects([0, 1300, 500], [1300, 0, 500], 100));
        // This line passes the top edge before entering the footprint.
        assert!(!part.intersects([0, 1500, 1500], [3000, 1500, 3500], 0));
        assert!(part.intersects([0, 1500, 1500], [3000, 1500, 2500], 0));
    }
}

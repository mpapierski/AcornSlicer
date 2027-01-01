//! Cartesian motion in mm and seconds. Limits depend on the directed path,
//! independently of the filament, requested feed rates and build volume.
use crate::{PrintPlan, SpeedPlan};
use pipeline::{Artifact, Result, Stage};
use std::hash::{Hash, Hasher};

/// XY dimensions come from the plate. A profile holds the rest of the
/// printer geometry and dynamics. Only the fields used by a stage are keyed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MachineProfile {
    pub axes: AxisLimits,
    pub controller: Option<crate::ControllerLimits>,
    pub junction_deviation_um: u32,
    pub build_height_um: u32,
    pub clearance: ToolheadClearance,
    pub procedures: ProcedureTimes,
}

/// What the printer needs for steps that a line of G-code only starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ProcedureTimes {
    pub load_ms: u32,
    pub unload_ms: u32,
    pub leveling_ms: u32,
}

/// How much room the printer needs between objects that it prints one after another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ToolheadClearance {
    /// How far the head reaches around the nozzle.
    pub radius_um: u32,
    /// From the tip of the nozzle to the underside of the gantry.
    pub gantry_height_um: u32,
    /// From the nozzle to the far side of the gantry in Y.
    pub rod_distance_um: u32,
    /// From the tip of the nozzle to the lid.
    pub lid_height_um: u32,
    /// How far the nozzle stands out of the head.
    pub nozzle_height_um: u32,
}

impl ToolheadClearance {
    /// Studio's defaults, for a printer that does not have them.
    pub const STUDIO: Self = Self {
        radius_um: 68_000,
        gantry_height_um: 40_000,
        rod_distance_um: 40_000,
        lid_height_um: 120_000,
        nozzle_height_um: 4_000,
    };
}

impl MachineProfile {
    pub const STANDARD: Self = Self {
        controller: None,
        axes: AxisLimits {
            velocity_mm_s: [300, 300, 12],
            acceleration_mm_s2: [3000, 3000, 150],
        },
        junction_deviation_um: 20,
        build_height_um: 250_000,
        clearance: ToolheadClearance {
            radius_um: 20_000,
            gantry_height_um: 25_000,
            ..ToolheadClearance::STUDIO
        },
        procedures: ProcedureTimes { load_ms: 0, unload_ms: 0, leveling_ms: 0 },
    };
    pub const COMPACT: Self = Self {
        controller: None,
        axes: AxisLimits {
            velocity_mm_s: [120, 120, 8],
            acceleration_mm_s2: [800, 800, 80],
        },
        junction_deviation_um: 10,
        build_height_um: 180_000,
        clearance: ToolheadClearance {
            radius_um: 15_000,
            gantry_height_um: 20_000,
            ..ToolheadClearance::STUDIO
        },
        procedures: ProcedureTimes { load_ms: 0, unload_ms: 0, leveling_ms: 0 },
    };
}
impl Default for MachineProfile {
    fn default() -> Self {
        Self::STANDARD
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AxisLimits {
    /// Cartesian axes in X, Y, Z order.
    pub velocity_mm_s: [u32; 3],
    pub acceleration_mm_s2: [u32; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct SegmentLimits {
    pub length_mm: f64,
    pub velocity_mm_s: f64,
    pub acceleration_mm_s2: f64,
    // Cosine of half the turn angle into this segment. One means straight.
    turn: f64,
}
impl Hash for SegmentLimits {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { length_mm, velocity_mm_s, acceleration_mm_s2, turn } = *self;
        [length_mm, velocity_mm_s, acceleration_mm_s2, turn].map(f64::to_bits).hash(h);
    }
}
pub type MotionLimits = Vec<SegmentLimits>;

impl Stage for AxisLimits {
    type Input = PrintPlan;
    type Output = MotionLimits;
    const NAME: &'static str = "Motion limits";
    fn settings(&self) -> String {
        let [vx, vy, vz] = self.velocity_mm_s;
        let [ax, ay, az] = self.acceleration_mm_s2;
        format!("XYZ · {vx}/{vy}/{vz} mm/s · {ax}/{ay}/{az} mm/s²")
    }
    fn run(&self, print: &PrintPlan) -> Result<MotionLimits> {
        if self.velocity_mm_s.contains(&0) || self.acceleration_mm_s2.contains(&0) {
            return Err("Axis speeds and accelerations must be positive".into());
        }
        if !print.moves.is_empty() && print.start.is_none() {
            return Err("Motion requires a starting position".into());
        }
        let mut limits = Vec::with_capacity(print.moves.len());
        let mut previous: Option<[f64; 3]> = None;
        for (from, m) in print.segments() {
            let delta: [f64; 3] = std::array::from_fn(|i| (m.to[i] as f64 - from[i] as f64) / 1000.);
            let length_mm = delta[0].hypot(delta[1]).hypot(delta[2]);
            if length_mm == 0. {
                return Err("Zero-length geometric move".into());
            }
            let direction = delta.map(|d| d / length_mm);
            let project = |values: [u32; 3]| {
                (0..3)
                    .filter(|&i| direction[i] != 0.)
                    .map(|i| values[i] as f64 / direction[i].abs())
                    .fold(f64::INFINITY, f64::min)
            };
            let turn = previous.map_or(0., |prev| {
                let dot: f64 = (0..3).map(|i| prev[i] * direction[i]).sum();
                if dot >= 1. - 1e-12 {
                    1.
                } else if dot <= -1. + 1e-12 {
                    0.
                } else {
                    ((1. + dot) / 2.).sqrt()
                }
            });
            limits.push(SegmentLimits {
                length_mm,
                velocity_mm_s: project(self.velocity_mm_s),
                acceleration_mm_s2: project(self.acceleration_mm_s2),
                turn,
            });
            previous = Some(direction);
        }
        Ok(limits)
    }
    fn bytes(p: &MotionLimits) -> usize {
        p.capacity() * size_of::<SegmentLimits>()
    }
}

/// A feed ceiling for an emitter and the estimated speed profile under it.
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    pub feed_mm_s: f64,
    pub entry_mm_s: f64,
    pub peak_mm_s: f64,
    pub exit_mm_s: f64,
    pub seconds: f64,
}
impl Hash for Motion {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { feed_mm_s, entry_mm_s, peak_mm_s, exit_mm_s, seconds } = *self;
        [feed_mm_s, entry_mm_s, peak_mm_s, exit_mm_s, seconds].map(f64::to_bits).hash(h);
    }
}

/// The emitter consumes the feed ceiling, independently of timing and
/// junction speeds. Expose that column as a separately keyed output.
#[derive(Default)]
pub(crate) struct Feeds(pub Vec<f64>);
impl Hash for Feeds {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self(feeds) = self;
        feeds.len().hash(h);
        for feed in feeds {
            feed.to_bits().hash(h);
        }
    }
}

/// Cached for constant-time comparison of nominal and cooled motion in Preview.
#[derive(Default)]
pub struct MotionTotals {
    pub seconds: f64,
    pub peak_mm_s: f64,
    /// Before any limit.
    pub requested_mm_s: f64,
}
impl Hash for MotionTotals {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { seconds, peak_mm_s, requested_mm_s } = *self;
        [seconds, peak_mm_s, requested_mm_s].map(f64::to_bits).hash(h);
    }
}

#[derive(Hash, Default)]
pub struct KinematicPlan {
    pub totals: MotionTotals,
    pub moves: Vec<Motion>,
    pub(crate) feeds: Artifact<Feeds>,
    pub axis_limited: usize,
    pub acceleration_limited: usize,
    pub flow_limited: usize,
    pub slowed_moves: usize,
    /// Sorted (move boundary, milliseconds) cooling waits.
    pub waits: Vec<(usize, u32)>,
}
impl KinematicPlan {
    pub fn waiting_seconds(&self) -> f64 {
        self.waits.iter().map(|(_, ms)| f64::from(*ms) / 1000.).sum()
    }
}

#[derive(Hash)]
pub(crate) struct Kinematics {
    pub junction_deviation_um: u32,
}
impl Stage for Kinematics {
    type Input = (
        Artifact<(Artifact<MotionLimits>, Artifact<SpeedPlan>)>,
        Artifact<Vec<usize>>,
    );
    type Output = KinematicPlan;
    const NAME: &'static str = "Kinematics";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "Trapezoidal · {:.3} mm junction deviation",
            self.junction_deviation_um as f64 / 1000.
        )
    }
    fn run(&self, input: &Self::Input) -> Result<KinematicPlan> {
        let (limits, speeds) = &*input.0;
        self.solve(limits, speeds, &input.1, None)
    }
    fn bytes(p: &KinematicPlan) -> usize {
        p.moves.capacity() * size_of::<Motion>()
            + p.feeds.0.capacity() * size_of::<f64>()
            + p.waits.capacity() * size_of::<(usize, u32)>()
    }
}
impl Kinematics {
    pub(crate) fn solve(
        &self,
        limits: &MotionLimits,
        speeds: &SpeedPlan,
        stops: &[usize],
        caps: Option<&[f64]>,
    ) -> Result<KinematicPlan> {
        let n = limits.len();
        if speeds.len() != n {
            return Err("Speed and limit counts disagree".into());
        }
        let feed =
            |i: usize| caps.map_or_else(|| limits[i].velocity_mm_s.min(speeds[i].actual_mm_s), |v| v[i]);
        // Work in squared velocity. The two outer junctions are at rest.
        let mut junction = vec![0.; n + 1];
        let deviation = self.junction_deviation_um as f64 / 1000.;
        for i in 1..n {
            let c = limits[i].turn;
            let mut cap = feed(i - 1).min(feed(i)).powi(2);
            if c < 1. {
                let a = limits[i - 1].acceleration_mm_s2.min(limits[i].acceleration_mm_s2);
                // Tangent arc whose maximum deviation from the corner is d.
                cap = cap.min(a * deviation * c / (1. - c));
            }
            junction[i] = cap;
        }
        for &stop in stops {
            junction[stop] = 0.;
        }
        // Brake early enough for every later junction, then enforce what
        // can actually be reached from the preceding junction.
        let gain = |i: usize| 2. * limits[i].acceleration_mm_s2 * limits[i].length_mm;
        for i in (0..n).rev() {
            junction[i] = junction[i].min(junction[i + 1] + gain(i));
        }
        for i in 0..n {
            junction[i + 1] = junction[i + 1].min(junction[i] + gain(i));
        }
        let mut plan = KinematicPlan {
            moves: Vec::with_capacity(n),
            ..Default::default()
        };
        for i in 0..n {
            let limit = limits[i];
            let rate = speeds[i];
            let a = limit.acceleration_mm_s2;
            let (start, end) = (junction[i], junction[i + 1]);
            let (entry, exit) = (start.sqrt(), end.sqrt());
            let ceiling = feed(i);
            // The ramps meet below the feed ceiling on short moves.
            let peak2 = (a * limit.length_mm + (start + end) / 2.).min(ceiling * ceiling);
            let peak = peak2.sqrt();
            let ramp_mm = ((peak2 - start) + (peak2 - end)) / (2. * a);
            let seconds = ((peak - entry) + (peak - exit)) / a + (limit.length_mm - ramp_mm).max(0.) / peak;
            plan.totals.seconds += seconds;
            plan.totals.peak_mm_s = plan.totals.peak_mm_s.max(peak);
            plan.moves.push(Motion {
                feed_mm_s: ceiling,
                entry_mm_s: entry,
                peak_mm_s: peak,
                exit_mm_s: exit,
                seconds,
            });
            plan.flow_limited +=
                usize::from(rate.flow_mm3_s > 0. && rate.actual_mm_s < rate.requested_mm_s);
            plan.axis_limited += usize::from(limit.velocity_mm_s < rate.actual_mm_s);
            plan.acceleration_limited += usize::from(peak2 < ceiling * ceiling);
            plan.totals.requested_mm_s = plan.totals.requested_mm_s.max(rate.requested_mm_s);
        }
        plan.feeds = Artifact::new(Feeds(plan.moves.iter().map(|m| m.feed_mm_s).collect()));
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LayerId, Move, MoveKind, Position, Rate};

    fn plan(points: &[Position], stops: &[usize], deviation: u32) -> KinematicPlan {
        let print = PrintPlan {
            start: Some([0; 3]),
            moves: points
                .iter()
                .map(|&to| Move {
                    to,
                    kind: MoveKind::Travel,
                    width_um: 0,
                    height_um: 0,
                    object: mesh::ObjectId(1),
                    layer: LayerId(0),
                })
                .collect(),
            travels: points.len(),
            ..Default::default()
        };
        let axes = AxisLimits {
            velocity_mm_s: [10, 20, 2],
            acceleration_mm_s2: [100, 100, 10],
        };
        let limits = axes.run(&print).unwrap();
        let speeds = vec![
            Rate {
                requested_mm_s: 100.,
                actual_mm_s: 100.,
                flow_mm3_s: 0.
            };
            points.len()
        ];
        let input = Artifact::new((Artifact::new(limits), Artifact::new(speeds)));
        Kinematics {
            junction_deviation_um: deviation,
        }
        .run(&(input, Artifact::new(stops.to_vec())))
        .unwrap()
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-8, "{a} ≠ {b}");
    }

    #[test]
    fn trapezoids_triangles_and_directional_limits() {
        let long = plan(&[[10_000, 0, 0]], &[], 20);
        let m = long.moves[0];
        near(m.feed_mm_s, 10.);
        near(m.seconds, 1.1); // 0.1 s up and down, 9 mm at full feed
        assert_eq!(long.axis_limited, 1);
        assert_eq!(long.acceleration_limited, 0);
        let short = plan(&[[250, 0, 0]], &[], 20);
        near(short.moves[0].peak_mm_s, 5.);
        near(short.moves[0].seconds, 0.1);
        assert_eq!(short.acceleration_limited, 1);
        let vertical = plan(&[[0, 0, 1_000]], &[], 20).moves[0];
        near(vertical.feed_mm_s, 2.);
        near(vertical.seconds, 0.7);
        let diagonal = plan(&[[3_000, 4_000, 0]], &[], 20).moves[0];
        near(diagonal.feed_mm_s, 10. / 0.6);
        near(
            diagonal.seconds,
            5. / diagonal.feed_mm_s + diagonal.feed_mm_s / (100. / 0.8),
        );
    }

    #[test]
    fn straight_lines_corners_reversals_and_filament_stops() {
        let points = [[5_000, 0, 0], [10_000, 0, 0]];
        let straight = plan(&points, &[], 0);
        near(straight.moves[0].exit_mm_s, 10.);
        near(straight.moves[0].seconds + straight.moves[1].seconds, 1.1);
        let stopped = plan(&points, &[1], 20);
        near(stopped.moves[0].exit_mm_s, 0.);
        near(stopped.moves[1].entry_mm_s, 0.);
        near(stopped.moves[0].seconds + stopped.moves[1].seconds, 1.2);
        let corner = plan(&[points[0], [5_000, 5_000, 0]], &[], 20);
        near(corner.moves[0].exit_mm_s, (2. * (1. + 2_f64.sqrt())).sqrt());
        near(corner.moves[0].exit_mm_s, corner.moves[1].entry_mm_s);
        near(plan(&[points[0], [0; 3]], &[], 20).moves[0].exit_mm_s, 0.);
        near(
            plan(&[points[0], [5_000, 5_000, 0]], &[], 0).moves[0].exit_mm_s,
            0.,
        );
    }

    #[test]
    fn braking_and_acceleration_propagate_across_multiple_segments() {
        let path = plan(
            &[[10, 0, 0], [20, 0, 0], [5000, 0, 0], [5010, 0, 0], [5020, 0, 0]],
            &[],
            20,
        );
        for (i, v2) in [2., 4., 4., 2., 0.].into_iter().enumerate() {
            near(path.moves[i].exit_mm_s.powi(2), v2);
        }
        near(path.moves[0].entry_mm_s, 0.);
        near(path.moves.iter().map(|m| m.seconds).sum(), 0.602);
    }
}

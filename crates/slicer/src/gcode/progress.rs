//! Sparse X1C display updates at completed XYZ move boundaries. Only the
//! model has a clock: vendor scripts may branch, probe or wait for heaters.
use crate::{KinematicPlan, RetractionPlan, Timing};
use pipeline::{Artifact, Result, Stage};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ProgressUpdate {
    /// Zero precedes startup. The final boundary follows all shutdown hooks.
    pub before_move: usize,
    pub percent: u8,
    pub remaining_minutes: u64,
}

#[derive(Hash)]
pub(crate) struct PlanProgress;

impl Stage for PlanProgress {
    type Input = (
        Artifact<(Artifact<KinematicPlan>, Artifact<RetractionPlan>)>,
        Artifact<crate::Notation>,
    );
    type Output = Vec<ProgressUpdate>;
    const NAME: &'static str = "Progress";

    fn settings(&self) -> String {
        "X1C · model time · whole percent and remaining minutes".into()
    }

    fn run(&self, (plan, notation): &Self::Input) -> Result<Self::Output> {
        let (motion, retractions) = &**plan;
        if motion.moves.is_empty() {
            return Ok(vec![]);
        }
        let seconds = Timing::from_motion(motion, retractions).seconds();
        if !seconds.is_finite() || seconds <= 0. {
            return Err("Invalid model duration for X1C progress".into());
        }
        // Round cumulative times, never individual segments. Reserve 100%
        // and zero minutes for the single notification after shutdown.
        let micros = |s: f64| (s * 1e6).round() as u64;
        let total = micros(seconds).max(1);
        let mut updates = Vec::new();
        let mut last = None;
        let mut elapsed = 0.;
        let mut filament = retractions.iter().peekable();
        let mut waits = motion.waits.iter().peekable();
        let mut curves = notation.curves.iter().map(|c| &c.moves).peekable();
        for (i, movement) in motion.moves.iter().enumerate() {
            if let Some((_, ms)) = waits.next_if(|(at, _)| *at == i) {
                elapsed += f64::from(*ms) / 1000.;
            }
            let done = micros(elapsed).min(total - 1);
            let percent = (u128::from(done) * 100 / u128::from(total)) as u8;
            let remaining_minutes = (total - done).div_ceil(60_000_000);
            // Nothing fits between the moves of one arc.
            while curves.next_if(|moves| moves.end <= i).is_some() {}
            let inside = curves.peek().is_some_and(|moves| moves.start < i);
            if last != Some((percent, remaining_minutes)) && !inside {
                updates.push(ProgressUpdate {
                    before_move: i,
                    percent,
                    remaining_minutes,
                });
                last = Some((percent, remaining_minutes));
            }
            // An E-only retract/prime belongs to the following move. A wipe
            // already has XYZ duration and must not be charged twice.
            while let Some(e) = filament.next_if(|e| e.before_move == i) {
                elapsed += e.seconds();
            }
            elapsed += movement.seconds;
        }
        updates.push(ProgressUpdate {
            before_move: motion.moves.len(),
            percent: 100,
            remaining_minutes: 0,
        });
        Ok(updates)
    }

    fn bytes(out: &Self::Output) -> usize {
        out.capacity() * size_of::<ProgressUpdate>()
    }
}

impl crate::Report {
    /// X1C display schedule in print order, absent for generic listings.
    pub fn x1c_progress(&self) -> Option<&[ProgressUpdate]> {
        Some(self.run.output(&self.plan.composition.as_ref()?.progress)?)
    }

    /// Studio's estimate of the whole listing, where the print takes its time from it.
    pub fn x1c_time(&self) -> Option<&Artifact<super::PrintTime>> {
        self.run.output(self.plan.composition.as_ref()?.time.as_ref()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FilamentMove, Motion, MotionTotals};

    fn schedule(
        seconds: &[f64],
        events: Vec<FilamentMove>,
        waits: Vec<(usize, u32)>,
    ) -> Vec<(usize, u8, u64)> {
        let motion = KinematicPlan {
            moves: seconds
                .iter()
                .map(|&seconds| Motion {
                    seconds,
                    feed_mm_s: 1.,
                    entry_mm_s: 0.,
                    peak_mm_s: 1.,
                    exit_mm_s: 0.,
                })
                .collect(),
            totals: MotionTotals {
                seconds: seconds.iter().sum(),
                peak_mm_s: 1.,
                requested_mm_s: 1.,
            },
            waits,
            ..Default::default()
        };
        let retractions = RetractionPlan::new(events, vec![], vec![]);
        PlanProgress
            .run(&(
                Artifact::new((Artifact::new(motion), Artifact::new(retractions))),
                Artifact::default(),
            ))
            .unwrap()
            .into_iter()
            .map(|u| (u.before_move, u.percent, u.remaining_minutes))
            .collect()
    }

    #[test]
    fn updates_follow_completed_motion_filament_and_waits() {
        let retract = FilamentMove {
            before_move: 0,
            delta_nm: -1_000_000,
            speed_mm_s: 1,
        };
        assert_eq!(
            schedule(&[29., 10., 60.], vec![retract], vec![(2, 20_000)]),
            [(0, 0, 2), (1, 25, 2), (2, 50, 1), (3, 100, 0)]
        );
        // The last wait counts toward total time, with completion after shutdown.
        assert_eq!(
            schedule(&[15., 15.], vec![], vec![(2, 30_000)]),
            [(0, 0, 1), (1, 25, 1), (2, 100, 0)]
        );
    }

    #[test]
    fn only_changed_pairs_are_reported_even_at_minute_boundaries() {
        assert!(schedule(&[], vec![], vec![]).is_empty());
        assert_eq!(schedule(&[0.01], vec![], vec![]), [(0, 0, 1), (1, 100, 0)]);
        assert_eq!(
            schedule(&[0.2, 0.2, 60.], vec![], vec![]),
            [(0, 0, 2), (2, 0, 1), (3, 100, 0)]
        );
        let dense = schedule(&[0.001; 10_000], vec![], vec![]);
        assert_eq!(dense.len(), 101);
        assert_eq!(dense[99], (9900, 99, 1));
    }
}

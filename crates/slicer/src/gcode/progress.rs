//! Sparse X1C display updates at completed XYZ move boundaries.
use pipeline::Artifact;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ProgressUpdate {
    /// Zero precedes startup. The final boundary follows all shutdown hooks.
    pub before_move: usize,
    pub percent: u8,
    pub remaining_minutes: u64,
}

impl crate::Report {
    /// X1C display schedule in print order, absent for generic listings and without the limits
    /// that Studio needs for its times.
    pub fn x1c_progress(&self) -> Option<&[ProgressUpdate]> {
        Some(&self.x1c_time()?.updates)
    }

    /// Studio's estimate of the whole listing, where the print takes its time from it.
    pub fn x1c_time(&self) -> Option<&Artifact<super::PrintTime>> {
        self.run.output(self.plan.composition.as_ref()?.time.as_ref()?)
    }
}

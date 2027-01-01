//! The settings of the panel that are not numbers: their values, and where a job or an object
//! keeps a value of its own.
use crate::options::OwnValue;
use profiles::JobOverrides;
use slicer::{HopStrategy, Overrides, Planning, Sequence, Switch, VerticalShell};

/// A value of one of these settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    VerticalShells(VerticalShell),
    NarrowFill(bool),
    FloatingShells(bool),
    PrintSequence(Sequence),
    InfillRetraction(bool),
    LayerRetraction(bool),
    LiftStrategy(HopStrategy),
    Wipe(bool),
    TimeLapse(bool),
}

impl Pick {
    /// What the panel offers, each with its name. Nothing for a setting that only a preset has.
    pub fn all(switch: Switch) -> Vec<(&'static str, Self)> {
        let on = |pick: fn(bool) -> Self| vec![("Off", pick(false)), ("On", pick(true))];
        match switch {
            Switch::VerticalShells => [
                ("Disabled", VerticalShell::Disabled),
                ("Partial", VerticalShell::Partial),
                ("Enabled", VerticalShell::Enabled),
            ]
            .map(|(name, value)| (name, Self::VerticalShells(value)))
            .into(),
            Switch::NarrowFill => on(Self::NarrowFill),
            Switch::FloatingShells => on(Self::FloatingShells),
            Switch::PrintSequence => [("By layer", Sequence::ByLayer), ("By object", Sequence::ByObject)]
                .map(|(name, value)| (name, Self::PrintSequence(value)))
                .into(),
            Switch::InfillRetraction => on(Self::InfillRetraction),
            Switch::LayerRetraction => on(Self::LayerRetraction),
            Switch::LiftStrategy => [
                ("Auto", HopStrategy::Auto),
                ("Slope", HopStrategy::Slope),
                ("Spiral", HopStrategy::Spiral),
                ("Normal", HopStrategy::Normal),
            ]
            .map(|(name, value)| (name, Self::LiftStrategy(value)))
            .into(),
            Switch::Wipe => on(Self::Wipe),
            Switch::TimeLapse => on(Self::TimeLapse),
            _ => Vec::new(),
        }
    }

    /// The value that a plan has.
    pub fn of(switch: Switch, p: &Planning) -> Option<Self> {
        Some(match switch {
            Switch::VerticalShells => Self::VerticalShells(p.vertical_shell),
            Switch::NarrowFill => Self::NarrowFill(p.detect_narrow_internal_solid_infill),
            Switch::FloatingShells => Self::FloatingShells(p.detect_floating_vertical_shell),
            Switch::PrintSequence => Self::PrintSequence(p.sequence),
            Switch::InfillRetraction => Self::InfillRetraction(p.reduce_infill_retraction),
            Switch::LayerRetraction => Self::LayerRetraction(p.machine.retraction.on_layer_change),
            Switch::LiftStrategy => Self::LiftStrategy(p.hop.strategy),
            Switch::Wipe => Self::Wipe(p.wipe.enabled),
            Switch::TimeLapse => Self::TimeLapse(p.job.time_lapse),
            _ => return None,
        })
    }

    pub fn put_in_job(self, job: &mut JobOverrides) {
        match self {
            Self::VerticalShells(value) => job.vertical_shell = Some(value),
            Self::NarrowFill(value) => job.detect_narrow_internal_solid_infill = Some(value),
            Self::FloatingShells(value) => job.detect_floating_vertical_shell = Some(value),
            Self::PrintSequence(value) => job.sequence = Some(value),
            Self::InfillRetraction(value) => job.reduce_infill_retraction = Some(value),
            Self::LayerRetraction(value) => job.retract_on_layer_change = Some(value),
            Self::LiftStrategy(value) => job.hop_strategy = Some(value),
            Self::Wipe(value) => job.wipe = Some(value),
            Self::TimeLapse(value) => job.time_lapse = Some(value),
        }
    }

    /// Returns whether objects have a value of their own.
    pub fn put_in_object(self, local: &mut Overrides) -> bool {
        match self {
            Self::VerticalShells(value) => local.vertical_shell = Some(value),
            Self::NarrowFill(value) => local.detect_narrow_internal_solid_infill = Some(value),
            Self::FloatingShells(value) => local.detect_floating_vertical_shell = Some(value),
            _ => return false,
        }
        true
    }
}

/// Where a job keeps its own value. None for a setting that only a preset has.
pub fn of_job(switch: Switch, job: &mut JobOverrides) -> Option<&mut dyn OwnValue> {
    Some(match switch {
        Switch::VerticalShells => &mut job.vertical_shell,
        Switch::NarrowFill => &mut job.detect_narrow_internal_solid_infill,
        Switch::FloatingShells => &mut job.detect_floating_vertical_shell,
        Switch::PrintSequence => &mut job.sequence,
        Switch::InfillRetraction => &mut job.reduce_infill_retraction,
        Switch::LayerRetraction => &mut job.retract_on_layer_change,
        Switch::LiftStrategy => &mut job.hop_strategy,
        Switch::Wipe => &mut job.wipe,
        Switch::TimeLapse => &mut job.time_lapse,
        _ => return None,
    })
}

/// Where an object keeps its own value. None for a setting of the whole plate.
pub fn of_object(switch: Switch, local: &mut Overrides) -> Option<&mut dyn OwnValue> {
    Some(match switch {
        Switch::VerticalShells => &mut local.vertical_shell,
        Switch::NarrowFill => &mut local.detect_narrow_internal_solid_infill,
        Switch::FloatingShells => &mut local.detect_floating_vertical_shell,
        _ => return None,
    })
}

pub fn job_has(switch: Switch, job: &JobOverrides) -> bool {
    of_job(switch, &mut job.clone()).is_some_and(|value| value.is_there())
}

pub fn object_has(switch: Switch, local: &Overrides) -> bool {
    of_object(switch, &mut local.clone()).is_some_and(|value| value.is_there())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value goes where the reset looks for it, and nowhere else.
    #[test]
    fn every_value_can_be_set_and_taken_back() {
        for switch in Switch::ALL {
            let all = Pick::all(switch);
            let mut of_nobody = JobOverrides::default();
            assert_eq!(all.is_empty(), of_job(switch, &mut of_nobody).is_none(), "{switch:?}");
            assert_eq!(all.is_empty(), Pick::of(switch, &Planning::default()).is_none(), "{switch:?}");
            for (name, pick) in all {
                let mut job = JobOverrides::default();
                pick.put_in_job(&mut job);
                assert!(!job.is_empty(), "{name}");
                let own = Switch::ALL.into_iter().filter(|&other| job_has(other, &job));
                assert_eq!(own.collect::<Vec<_>>(), [switch], "{name}");
                of_job(switch, &mut job).unwrap().clear();
                assert!(job.is_empty(), "{name}");

                let mut local = Overrides::default();
                let kept = pick.put_in_object(&mut local);
                assert_eq!(kept, object_has(switch, &local), "{name}");
                let mut planning = Planning::default();
                local.apply_shells(&mut planning);
                assert!(!kept || Pick::of(switch, &planning) == Some(pick), "{name}");
                if let Some(value) = of_object(switch, &mut local) {
                    value.clear();
                }
                assert_eq!(local, Overrides::default(), "{name}");
            }
        }
    }

    /// The plan of a job has the value that was chosen, and the cards call it the same.
    #[test]
    fn a_chosen_value_gets_to_the_plan() {
        let registry = profiles::Registry::native();
        for switch in Switch::ALL {
            let mut words = std::collections::HashSet::new();
            for (name, pick) in Pick::all(switch) {
                let mut job = registry.initial_job();
                pick.put_in_job(&mut job.overrides);
                let planning = registry.resolve(&job).unwrap().options.planning;
                assert_eq!(Pick::of(switch, &planning), Some(pick), "{name}");
                let value = switch.value(&planning);
                assert!(words.insert(value.clone()), "{value}");
                if matches!(name, "On" | "Off") {
                    assert_eq!(value, name.to_lowercase());
                }
            }
        }
    }
}

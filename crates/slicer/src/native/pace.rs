// SPDX-License-Identifier: AGPL-3.0-only
//! Speeds of Studio's paths, before and after slowing down for cooling.
use super::motion::Script;
use super::route::{Route, speeds};
use crate::kinematics::Feeds;
use crate::machine::{ExtrusionSettings, FilamentMapping, FlowDemand, Rate, SpeedPlan};
use crate::{SlowdownSettings, SpeedSettings};
use pipeline::{Artifact, Result, Stage};
use studio::cooling::{self, Editor};
use studio::motion::Command;

/// In mm/s, for each speed that the script sets.
#[derive(Hash)]
pub(crate) struct Paces {
    pub printed: Artifact<Feeds>,
    pub cooled: Artifact<Feeds>,
}

/// The speeds of `GCode::_extrude()`, then `CoolingBuffer`.
#[derive(Hash)]
pub(crate) struct Pace {
    pub speed: SpeedSettings,
    pub slowdown: SlowdownSettings,
    pub extrusion: ExtrusionSettings,
}

impl Stage for Pace {
    type Input = (Artifact<Route>, Artifact<Script>);
    type Output = Paces;
    const NAME: &'static str = "Path speeds";
    fn settings(&self) -> String {
        let SlowdownSettings { min_layer_ms, min_print_mm_s, .. } = self.slowdown;
        format!(
            "Layers under {} s slow down to {min_print_mm_s} mm/s, the fastest paths first",
            f64::from(min_layer_ms) / 1000.
        )
    }
    fn run(&self, (route, script): &Self::Input) -> Result<Paces> {
        let speeds = speeds(&self.speed);
        let settings = cooling::Settings {
            layer_time: self.slowdown.min_layer_ms as f32 / 1000.,
            slowest: self.slowdown.min_print_mm_s as f32,
        };
        let filament = FilamentMapping::new(self.extrusion.filament_diameter_um)?
            .length_mm(f64::from(self.extrusion.multiplier_permille) / 1000.);
        let mut editor = Editor::new(settings, self.speed.travel_mm_s.into());
        let count = route.0.iter().map(|stack| stack.len()).max().unwrap_or(0);
        let mut paths = (0..count).flat_map(|layer| {
            let strokes = route.0.iter().filter_map(move |stack| stack.get(layer));
            let paths = strokes.flat_map(|s| s.0.iter().flat_map(|stroke| &stroke.paths));
            paths.map(move |path| (path, layer == 0))
        });
        let (mut printed, mut cooled) = (Vec::new(), Vec::new());
        let mut now = 0.;
        for layer in &script.0 {
            let mut commands = layer.clone();
            let mut wipes = false;
            for command in &mut commands {
                match command {
                    Command::WipeStart | Command::WipeEnd => {
                        wipes = matches!(command, Command::WipeStart);
                    }
                    Command::Speed { speed, .. } => {
                        // A wipe is as fast as the path before it.
                        if !wipes {
                            let (path, on_bed) = paths.next().ok_or("More speeds than paths")?;
                            now = speeds.printed(path, on_bed);
                        }
                        *speed = now * 60.;
                        printed.push(now);
                    }
                    Command::Line { filament: Some(amount), .. }
                    | Command::Arc { filament: Some(amount), .. }
                        if *amount > 0. =>
                    {
                        *amount *= filament;
                    }
                    _ => {}
                }
            }
            cooled.extend(editor.layer(&commands).iter().map(|feed| feed / 60.));
        }
        if paths.next().is_some() {
            return Err("More paths than speeds".into());
        }
        Ok(Paces {
            printed: Artifact::new(Feeds(printed)),
            cooled: Artifact::new(Feeds(cooled)),
        })
    }
    fn bytes(out: &Paces) -> usize {
        (out.printed.0.capacity() + out.cooled.0.capacity()) * size_of::<f64>()
    }
}

/// Gives the speeds to the moves of the plan.
#[derive(Hash)]
pub(crate) struct MoveRates(pub SpeedSettings);

impl Stage for MoveRates {
    /// The last two are the speed of each move among the speeds, and those.
    type Input = (Artifact<(Artifact<Vec<FlowDemand>>, Artifact<Vec<Option<u32>>>)>, Artifact<Feeds>);
    type Output = SpeedPlan;
    const NAME: &'static str = SpeedSettings::NAME;
    fn settings(&self) -> String {
        self.0.settings()
    }
    fn run(&self, (input, speeds): &Self::Input) -> Result<SpeedPlan> {
        let (demand, paces) = &**input;
        if demand.len() != paces.len() {
            return Err("Speeds do not cover every move".into());
        }
        let rate = |(d, pace): (&FlowDemand, &Option<u32>)| {
            let requested = f64::from(self.0.requested(d));
            let of = |&i: &u32| speeds.0.get(i as usize).copied().ok_or("Missing speed of a path");
            let actual_mm_s = pace.as_ref().map_or(Ok(requested), of)?;
            Ok(Rate {
                requested_mm_s: actual_mm_s.max(requested).round() as u32,
                actual_mm_s,
                flow_mm3_s: actual_mm_s * d.area_mm2,
            })
        };
        demand.iter().zip(paces.iter()).map(rate).collect()
    }
    fn bytes(out: &SpeedPlan) -> usize {
        SpeedSettings::bytes(out)
    }
}

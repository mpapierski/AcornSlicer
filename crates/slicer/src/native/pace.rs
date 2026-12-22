// SPDX-License-Identifier: AGPL-3.0-only
//! Speeds of Studio's paths, before and after slowing down for cooling, and the layers as text.
use super::motion::Script;
use super::route::{Route, Strokes, speeds};
use crate::kinematics::Feeds;
use crate::machine::{ExtrusionSettings, FilamentMapping, FlowDemand, Rate, SpeedPlan};
use crate::cooling::Seconds;
use crate::{SlowdownSettings, SpeedSettings};
use pipeline::{Artifact, Port, Result, Stage};
use std::hash::{Hash, Hasher};
use studio::cooling::{self, Editor, Text};
use studio::motion::Command;

/// A layer of the script with the paths that its speeds belong to.
#[derive(Hash)]
pub(crate) struct Unpaced {
    on_bed: bool,
    commands: Artifact<Vec<Command>>,
    strokes: Vec<Artifact<Strokes>>,
}

impl Unpaced {
    fn all((route, script): &(Artifact<Route>, Artifact<Script>)) -> Vec<Artifact<Self>> {
        let layer = |layer: &super::motion::ScriptLayer| {
            let strokes = route.0.iter().filter_map(|stack| stack.get(layer.layer)).cloned();
            Artifact::new(Self {
                on_bed: layer.layer == 0,
                commands: layer.commands.clone(),
                strokes: strokes.collect(),
            })
        };
        script.layers.iter().map(layer).collect()
    }
}

/// What a layer leaves to the next.
#[derive(Clone, Copy)]
pub(crate) struct Nozzle {
    editor: Editor,
    /// Of the last path, in mm/s.
    pub speed: f64,
}

impl Hash for Nozzle {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (self.editor, self.speed.to_bits()).hash(h);
    }
}

/// A layer of the script with all its numbers.
#[derive(Hash)]
pub(crate) struct Paced {
    /// In mm/s, for each speed that the script sets.
    printed: Feeds,
    cooled: Feeds,
    /// How long it takes after the slowdown.
    pub seconds: Seconds,
    pub text: Artifact<Text>,
    pub end: Nozzle,
}

/// The speeds of `GCode::_extrude()`, then `CoolingBuffer`.
#[derive(Hash)]
pub(crate) struct Pace {
    pub speed: SpeedSettings,
    pub slowdown: SlowdownSettings,
    pub overhang_fan: Option<u8>,
    pub extrusion: ExtrusionSettings,
}

impl Stage for Pace {
    type Input = (Artifact<Unpaced>, Artifact<Nozzle>);
    type Output = Paced;
    const NAME: &'static str = "Layer G-code";
    fn settings(&self) -> String {
        let SlowdownSettings { min_layer_ms, min_print_mm_s, .. } = self.slowdown;
        format!(
            "Layers under {} s slow down to {min_print_mm_s} mm/s, the fastest paths first",
            f64::from(min_layer_ms) / 1000.
        )
    }
    fn run(&self, (layer, start): &Self::Input) -> Result<Paced> {
        let speeds = speeds(&self.speed);
        let settings = cooling::Settings {
            layer_time: self.slowdown.min_layer_ms as f32 / 1000.,
            slowest: self.slowdown.min_print_mm_s as f32,
            overhang_fan: self.overhang_fan,
        };
        let filament = FilamentMapping::new(self.extrusion.filament_diameter_um)?
            .length_mm(f64::from(self.extrusion.multiplier_permille) / 1000.);
        let strokes = layer.strokes.iter().flat_map(|s| &s.strokes);
        let mut paths = strokes.flat_map(|stroke| &stroke.paths);
        let mut commands = layer.commands.to_vec();
        let (mut printed, mut wipes) = (Vec::new(), false);
        let mut end = **start;
        for command in &mut commands {
            match command {
                Command::WipeStart | Command::WipeEnd => {
                    wipes = matches!(command, Command::WipeStart);
                }
                Command::Speed { speed, .. } => {
                    // A wipe is as fast as the path before it.
                    if !wipes {
                        let path = paths.next().ok_or("More speeds than paths")?;
                        end.speed = speeds.printed(path, layer.on_bed);
                    }
                    *speed = end.speed * 60.;
                    printed.push(end.speed);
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
        if paths.next().is_some() {
            return Err("More paths than speeds".into());
        }
        let cooled = end.editor.layer(&commands, &settings);
        Ok(Paced {
            printed: Feeds(printed),
            seconds: Seconds(cooled.seconds),
            text: Artifact::new(cooled.write(&commands)),
            cooled: Feeds(cooled.speeds.iter().map(|feed| feed / 60.).collect()),
            end,
        })
    }
    fn bytes(out: &Paced) -> usize {
        (out.printed.0.capacity() + out.cooled.0.capacity()) * size_of::<f64>()
            + out.text.text.capacity()
            + out.text.lines.capacity() * size_of::<(u32, u32)>()
    }
}

/// The speeds and texts of all layers.
pub(crate) struct Paces {
    pub layers: Port<Vec<Artifact<Paced>>>,
    pub printed: Port<Feeds>,
    pub cooled: Port<Feeds>,
    pub seconds: Port<Vec<Seconds>>,
}

impl Pace {
    pub(crate) fn build(self, route: &Port<Route>, script: &Port<Script>) -> Paces {
        let start = Nozzle { editor: Editor::new(self.speed.travel_mm_s.into()), speed: 0. };
        let layers = route
            .zip(script)
            .derive("Paths of each layer", Unpaced::all)
            .scan_items(start, self, |layer| layer.end);
        let all = |of: fn(&Paced) -> &Feeds| {
            move |layers: &Vec<Artifact<Paced>>| {
                Feeds(layers.iter().flat_map(|layer| &of(layer).0).copied().collect())
            }
        };
        Paces {
            printed: layers.derive("Printed speeds", all(|layer| &layer.printed)),
            cooled: layers.derive("Cooled speeds", all(|layer| &layer.cooled)),
            seconds: layers.derive("Layer durations", |layers| {
                layers.iter().map(|layer| layer.seconds).collect()
            }),
            layers,
        }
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

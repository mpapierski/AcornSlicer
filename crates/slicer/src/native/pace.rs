// SPDX-License-Identifier: AGPL-3.0-only
//! Speeds of Studio's paths, before and after slowing down for cooling, and the layers as text.
use super::motion::{Script, ScriptLayer};
use super::route::{OnPlate, Strokes, speeds};
use super::{At, Facts, Results, Run, Show, StageResult, StageView};
use crate::kinematics::Feeds;
use crate::machine::{ExtrusionSettings, FilamentMapping, FlowDemand, Rate, SpeedPlan};
use crate::cooling::Seconds;
use crate::{SlowdownSettings, Speed, SpeedSettings};
use pipeline::{Artifact, LayerId, Port, Result, Stage};
use std::hash::{Hash, Hasher};
use studio::cooling::{self, Editor, Step, Text};
use studio::extrusion::Path;
use studio::motion::Command;
use studio::order::Stroke;
use studio::speed::Speeds;

/// The paths of a layer that Studio starts.
#[derive(Hash)]
struct Strung {
    /// For each path.
    on_bed: Vec<bool>,
    strokes: Vec<Artifact<Strokes>>,
}

/// Each path with its stroke.
fn paths(strokes: &[Artifact<Strokes>]) -> impl Iterator<Item = (&Stroke, &Path)> {
    let strokes = strokes.iter().flat_map(|s| &s.strokes);
    strokes.flat_map(|stroke| stroke.paths.iter().map(move |path| (stroke, path)))
}

/// `GCode::_extrude()`: the speed of each path, in mm/s.
#[derive(Hash)]
struct PathSpeeds(Speeds);

impl Stage for PathSpeeds {
    type Input = Strung;
    type Output = Feeds;
    const NAME: &'static str = "Path speeds";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        let Speeds { walls, sparse, solid, top, small_loop, small_radius, .. } = &self.0;
        format!(
            "Outer walls {} · inner walls {} · loops up to {small_radius} mm radius {small_loop} · sparse fill {sparse} · solid fill {solid} · top {top} mm/s · smoothing {}",
            walls.outer_wall, walls.inner_wall, walls.smoothing
        )
    }
    fn run(&self, layer: &Strung) -> Result<Feeds> {
        let paths = paths(&layer.strokes).zip(&layer.on_bed);
        let speed = |((stroke, path), &on_bed): ((&Stroke, &Path), &bool)| {
            self.0.printed(path, on_bed, stroke.loop_length)
        };
        Ok(Feeds(paths.map(speed).collect()))
    }
    fn bytes(out: &Feeds) -> usize {
        out.0.capacity() * size_of::<f64>()
    }
}

/// A layer of the script with the speeds of its paths.
#[derive(Hash)]
pub(crate) struct Unpaced {
    commands: Artifact<Vec<Command>>,
    speeds: Artifact<Feeds>,
    /// How many speeds the script sets after the layer, on the way to another object. They are not
    /// cooled.
    after: usize,
    /// Where the nozzle waits before the first layer of an object after another.
    restart: Option<[u64; 3]>,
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
        let Self { editor, speed } = self;
        (editor, speed.to_bits()).hash(h);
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
    /// Where the fan may turn, as it needs them.
    pub steps: Artifact<Vec<Step>>,
    pub text: Artifact<Text>,
    pub end: Nozzle,
}

/// `CoolingBuffer`, and the lines of `GCodeWriter`.
#[derive(Hash)]
struct Cool {
    /// Layers that take less slow down. None slows none down.
    layer_ms: Option<u32>,
    /// None is for any speed.
    slowest: Option<Speed>,
    overhang_fan: Option<u8>,
    extrusion: ExtrusionSettings,
    /// The cooling takes it for the speed of what comes before its first line.
    travel: Speed,
}

/// What decides on the speeds.
pub(crate) struct Pace {
    pub speed: SpeedSettings,
    /// Below an object that starts above the bed.
    pub gap: bool,
    pub slowdown: SlowdownSettings,
    pub overhang_fan: Option<u8>,
    pub extrusion: ExtrusionSettings,
}

impl Stage for Cool {
    type Input = (Artifact<Unpaced>, Artifact<Nozzle>);
    type Output = Paced;
    const NAME: &'static str = "Layer G-code";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        let fan = match self.overhang_fan {
            Some(0) => "outer walls".into(),
            Some(degree) => format!("overhangs from degree {degree}"),
            None => "no overhangs".into(),
        };
        let slows = self.layer_ms.map_or("Without slowdown".into(), |ms| {
            let to = self.slowest.map_or(String::new(), |speed| format!(" to {speed} mm/s"));
            format!("Layers under {} s slow down{to}, the fastest paths first", f64::from(ms) / 1000.)
        });
        format!("{slows} · marks {fan} for the fan")
    }
    fn run(&self, (layer, start): &Self::Input) -> Result<Paced> {
        let settings = cooling::Settings {
            layer_time: self.layer_ms.map(|ms| ms as f32 / 1000.),
            slowest: self.slowest.map_or(0., Speed::mm_s) as f32,
            overhang_fan: self.overhang_fan,
        };
        // `Extruder::e_per_mm3()`
        let per_mm3 = FilamentMapping::new(self.extrusion.filament_diameter_nm)?
            .length_mm(self.extrusion.multiplier());
        let mut speeds = layer.speeds.0.iter();
        let mut commands = layer.commands.to_vec();
        let (mut printed, mut wipes) = (Vec::new(), false);
        let mut end = **start;
        if let Some(at) = layer.restart {
            end.editor = Editor::reset(at.map(f64::from_bits), self.travel.mm_s());
        }
        for command in &mut commands {
            match command {
                Command::WipeStart | Command::WipeEnd => {
                    wipes = matches!(command, Command::WipeStart);
                }
                Command::Speed { speed, .. } => {
                    // A wipe is as fast as the path before it.
                    if !wipes {
                        end.speed = *speeds.next().ok_or("More speeds than paths")?;
                    }
                    *speed = end.speed * 60.;
                    printed.push(end.speed);
                }
                command => command.feed(per_mm3),
            }
        }
        if speeds.next().is_some() {
            return Err("More paths than speeds".into());
        }
        let cooled = end.editor.layer(&commands, &settings);
        // Those are wipes, too.
        let after = std::iter::repeat_n(end.speed, layer.after);
        printed.extend(after.clone());
        Ok(Paced {
            printed: Feeds(printed),
            seconds: Seconds(cooled.seconds),
            text: Artifact::new(cooled.write(&commands)),
            steps: Artifact::new(cooled.steps),
            cooled: Feeds(cooled.speeds.iter().map(|feed| feed / 60.).chain(after).collect()),
            end,
        })
    }
    fn bytes(out: &Paced) -> usize {
        (out.printed.0.capacity() + out.cooled.0.capacity()) * size_of::<f64>()
            + out.steps.capacity() * size_of::<Step>()
            + out.text.text.capacity()
            + out.text.lines.capacity() * size_of::<(u32, u32)>()
    }
}

/// Finds the speeds of the paths of a layer.
struct Printed {
    script: Port<Script>,
    route: OnPlate,
    speeds: Port<Vec<Artifact<Feeds>>>,
}

impl Results for Printed {
    fn number(&self, run: &Run, at: At) -> Option<LayerId> {
        run.output(&self.script)?.number(at).map(LayerId)
    }
    fn at<'a>(&self, run: &'a Run, at: At) -> Option<StageResult<'a>> {
        let number = self.number(run, at)?;
        self.route.with_speeds(run, at, run.output(&self.speeds)?.get(number.0)?)
    }
}

/// Finds the text of a layer, or what else depends on it.
pub(super) struct Started<T> {
    pub script: Port<Script>,
    pub layers: Port<Vec<Artifact<T>>>,
}

impl<T: Show + pipeline::Data> Results for Started<T> {
    fn number(&self, run: &Run, at: At) -> Option<LayerId> {
        run.output(&self.script)?.number(at).map(LayerId)
    }
    fn at<'a>(&self, run: &'a Run, at: At) -> Option<StageResult<'a>> {
        let number = self.number(run, at)?;
        run.output(&self.layers)?.get(number.0).map(StageResult::of)
    }
}

impl Show for Paced {
    fn facts(&self, out: &mut Facts) {
        let speeds = self.printed.0.iter().zip(&self.cooled.0);
        // The text has two decimals of mm/min.
        let slowed = speeds.clone().filter(|(printed, cooled)| **cooled < **printed - 0.01);
        out.say("Time after the slowdown", format!("{:.2} s", self.seconds.0));
        out.say("Slowed speeds", format!("{} of {}", slowed.count(), speeds.len()));
        out.count("Lines", self.text.lines.len());
    }
}

/// The speeds and texts of all layers.
pub(crate) struct Paces {
    /// The stage that finds the speeds of paths.
    pub speeds: StageView,
    /// The one that slows them down and writes them.
    pub text: StageView,
    pub layers: Port<Vec<Artifact<Paced>>>,
    pub printed: Port<Feeds>,
    pub cooled: Port<Feeds>,
}

impl Pace {
    pub(crate) fn build(self, route: &OnPlate, script: &Port<Script>) -> Paces {
        let start = Nozzle { editor: Editor::new(self.speed.travel_mm_s.mm_s()), speed: 0. };
        let speeds = route
            .layers
            .zip(script)
            .derive("Paths of the script", |(layers, script)| {
                let strung = |layer: &ScriptLayer| {
                    let printed = layers[layer.ordered].printed();
                    let strokes: Vec<_> = printed.map(|(_, strokes)| strokes.clone()).collect();
                    Artifact::new(Strung { on_bed: layer.on_bed(paths(&strokes).map(|(_, path)| path)), strokes })
                };
                script.layers.iter().map(strung).collect::<Vec<_>>()
            })
            .map_items(PathSpeeds(speeds(&self.speed, self.gap)));
        let slows = self.slowdown.enabled;
        let layers = script
            .zip(&speeds)
            .derive("Script with speeds", |(script, speeds)| {
                let unpaced = |(layer, speeds): (&ScriptLayer, &Artifact<Feeds>)| {
                    Artifact::new(Unpaced {
                        commands: layer.commands.clone(),
                        speeds: speeds.clone(),
                        after: layer.after.iter().filter(|c| matches!(c, Command::Speed { .. })).count(),
                        restart: layer.restart,
                    })
                };
                script.layers.iter().zip(&**speeds).map(unpaced).collect::<Vec<_>>()
            })
            .scan_items(
                start,
                Cool {
                    layer_ms: slows.then_some(self.slowdown.min_layer_ms),
                    slowest: self.slowdown.min_print_mm_s.filter(|_| slows),
                    overhang_fan: self.overhang_fan,
                    extrusion: self.extrusion,
                    travel: self.speed.travel_mm_s,
                },
                |layer| layer.end,
            );
        let all = |of: fn(&Paced) -> &Feeds| {
            move |layers: &Vec<Artifact<Paced>>| {
                Feeds(layers.iter().flat_map(|layer| &of(layer).0).copied().collect())
            }
        };
        let printed = Printed { script: script.clone(), route: route.clone(), speeds: speeds.clone() };
        let text = Started { script: script.clone(), layers: layers.clone() };
        Paces {
            speeds: StageView::new(&speeds.node, printed),
            text: StageView::new(&layers.node, text),
            printed: layers.derive("Printed speeds", all(|layer| &layer.printed)),
            cooled: layers.derive("Cooled speeds", all(|layer| &layer.cooled)),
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
            let requested = self.0.requested(d);
            let of = |&i: &u32| speeds.0.get(i as usize).copied().ok_or("Missing speed of a path");
            let actual_mm_s = pace.as_ref().map_or(Ok(requested), of)?;
            Ok(Rate {
                requested_mm_s: actual_mm_s.max(requested),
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

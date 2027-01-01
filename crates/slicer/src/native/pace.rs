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

/// The speeds of the paths of a layer, in mm/s.
#[derive(Hash)]
struct Planned {
    /// As the settings ask for them.
    asked: Feeds,
    /// As fast as the filament melts at most.
    printed: Artifact<Feeds>,
}

/// `GCode::_extrude()`: the speed of each path.
#[derive(Hash)]
struct PathSpeeds(Speeds);

impl Stage for PathSpeeds {
    type Input = Strung;
    type Output = Planned;
    const NAME: &'static str = "Path speeds";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        let all = &self.0;
        let walls = &all.walls;
        let speed = |mm_s: f64| if mm_s == 0. { "as the filament flows".into() } else { mm_s.to_string() };
        let overhangs = walls.overhangs.map_or("off".into(), |speeds| {
            speeds.map(|mm_s| if mm_s == 0. { "–".into() } else { mm_s.to_string() }).join("/")
        });
        format!(
            "First layer {} · its bottom {} · outer walls {} · inner walls {} · overhangs {overhangs} · loops up to {} mm radius {} · sparse fill {} · gaps {} · solid fill {} · vertical shells {} · top {} · bridges {} mm/s · max {} mm³/s · smoothing {}",
            walls.first_layer.map_or("auto".into(), speed),
            speed(all.first_layer_infill),
            speed(walls.outer_wall),
            speed(walls.inner_wall),
            all.small_radius,
            if all.small_loop == 0. { "without limit".into() } else { all.small_loop.to_string() },
            speed(all.sparse),
            speed(all.gap),
            speed(all.solid),
            speed(all.vertical_shell),
            speed(all.top),
            speed(walls.bridge),
            walls.flow,
            walls.smoothing
        )
    }
    fn run(&self, layer: &Strung) -> Result<Planned> {
        let each = |speed: fn(&Speeds, &Path, bool, Option<f64>) -> f64| {
            let of = |((stroke, path), &on_bed): ((&Stroke, &Path), &bool)| {
                speed(&self.0, path, on_bed, stroke.loop_length)
            };
            Feeds(paths(&layer.strokes).zip(&layer.on_bed).map(of).collect())
        };
        Ok(Planned { asked: each(Speeds::asked), printed: Artifact::new(each(Speeds::printed)) })
    }
    fn bytes(out: &Planned) -> usize {
        (out.asked.0.capacity() + out.printed.0.capacity()) * size_of::<f64>()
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
    /// For each speed that the script sets, the path that it is for. None is for a wipe.
    paths: Vec<Option<u32>>,
    /// In mm/s, for the same.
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
    const VERSION: u32 = 4;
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
        let mut speeds = (0..).zip(&layer.speeds.0);
        let mut commands = layer.commands.to_vec();
        let (mut printed, mut paths, mut wipes) = (Vec::new(), Vec::new(), false);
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
                    let path = if wipes { None } else { Some(speeds.next().ok_or("More speeds than paths")?) };
                    end.speed = path.map_or(end.speed, |(_, &speed)| speed);
                    *speed = end.speed * 60.;
                    printed.push(end.speed);
                    paths.push(path.map(|(number, _)| number));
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
        paths.resize(printed.len(), None);
        Ok(Paced {
            paths,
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
            + out.paths.capacity() * size_of::<Option<u32>>()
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
    /// For each speed that the script sets: as the settings ask for it, as far as the filament
    /// melts that fast, and after the slowdown.
    pub asked: Port<Feeds>,
    pub printed: Port<Feeds>,
    pub cooled: Port<Feeds>,
}

impl Pace {
    pub(crate) fn build(self, route: &OnPlate, script: &Port<Script>) -> Paces {
        let start = Nozzle { editor: Editor::new(self.speed.travel_mm_s.mm_s()), speed: 0. };
        let planned = route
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
        let speeds = planned.derive("Printed speeds of paths", |layers| {
            layers.iter().map(|layer| layer.printed.clone()).collect::<Vec<_>>()
        });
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
        // Nobody asks for the speed of a wipe.
        let asked = planned.zip(&layers).derive("Asked speeds", |(planned, layers)| {
            let layer = |(planned, paced): (&Artifact<Planned>, &Artifact<Paced>)| {
                let (planned, paced) = (planned.clone(), paced.clone());
                (0..paced.paths.len()).map(move |i| match paced.paths[i] {
                    Some(path) => planned.asked.0[path as usize],
                    None => paced.printed.0[i],
                })
            };
            Feeds(planned.iter().zip(&**layers).flat_map(layer).collect())
        });
        let printed = Printed { script: script.clone(), route: route.clone(), speeds };
        let text = Started { script: script.clone(), layers: layers.clone() };
        Paces {
            speeds: StageView::new(&planned.node, printed),
            text: StageView::new(&layers.node, text),
            asked,
            printed: layers.derive("Printed speeds", all(|layer| &layer.printed)),
            cooled: layers.derive("Cooled speeds", all(|layer| &layer.cooled)),
            layers,
        }
    }
}

/// What a move deposits, and which of the speeds is its own.
type OfMoves = (Artifact<Vec<FlowDemand>>, Artifact<Vec<Option<u32>>>);

/// Gives the speeds to the moves of the plan. Travels have one for all.
#[derive(Hash)]
pub(crate) struct MoveRates {
    pub travel_mm_s: Speed,
}

impl Stage for MoveRates {
    /// The speeds that are asked for come before those that the plan has.
    type Input = (Artifact<OfMoves>, Artifact<(Artifact<Feeds>, Artifact<Feeds>)>);
    type Output = SpeedPlan;
    const NAME: &'static str = "Speed";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!("Of each path · travels {} mm/s", self.travel_mm_s)
    }
    fn run(&self, (moves, speeds): &Self::Input) -> Result<SpeedPlan> {
        let (demand, paces) = &**moves;
        let (asked, planned) = &**speeds;
        if demand.len() != paces.len() {
            return Err("Speeds do not cover every move".into());
        }
        let travel = self.travel_mm_s.mm_s();
        let rate = |(d, pace): (&FlowDemand, &Option<u32>)| {
            let of = |feeds: &Feeds| match pace {
                Some(i) => feeds.0.get(*i as usize).copied().ok_or("Missing speed of a path"),
                None => Ok(travel),
            };
            let (asked, actual_mm_s) = (of(asked)?, of(planned)?);
            // A wipe is a travel that is as slow as the path before it.
            let requested = if d.area_mm2 == 0. { travel } else { asked };
            Ok(Rate {
                requested_mm_s: actual_mm_s.max(requested),
                actual_mm_s,
                flow_mm3_s: actual_mm_s * d.area_mm2,
            })
        };
        demand.iter().zip(paces.iter()).map(rate).collect()
    }
    fn bytes(out: &SpeedPlan) -> usize {
        out.capacity() * size_of::<Rate>()
    }
}

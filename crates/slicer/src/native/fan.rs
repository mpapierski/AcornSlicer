// SPDX-License-Identifier: AGPL-3.0-only
//! The part fan over Studio's layers, once it is known how long they take. The layers themselves
//! do not depend on it.
use super::motion::{Moves, Script};
use super::pace::{Paced, Started};
use super::{Facts, Show, StageView};
use crate::FanSettings;
use crate::cooling::{FanTurn, LayerFan, Moment, Seconds};
use pipeline::{Artifact, Port, Result, Stage};
use studio::cooling::{Running, Step, Turn};
use studio::motion::{Command, Mark};

/// What decides on the fan of a layer.
#[derive(Hash)]
struct Timed {
    number: u32,
    /// The first layer of an object after another: Studio no longer knows how fast the fan is.
    restart: bool,
    seconds: Seconds,
    steps: Artifact<Vec<Step>>,
}

/// `GCodeEditor::write_layer_gcode()`
#[derive(Hash)]
struct Blow {
    fan: FanSettings,
    /// Layers this short need the fastest fan.
    full_fan_ms: u32,
}

/// The fan on a layer, by the commands that come next.
#[derive(Hash)]
pub(crate) struct Blown {
    percent: u32,
    pub turns: Artifact<Vec<Turn>>,
    left: Running,
}

impl Stage for Blow {
    type Input = (Artifact<Timed>, Artifact<Running>);
    type Output = Blown;
    const NAME: &'static str = "Part fan";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        let overhangs = self.fan.overhang.map(|fan| format!(" · overhangs {}", fan.describe()));
        self.fan.description() + &overhangs.unwrap_or_default()
    }
    fn run(&self, (layer, before): &Self::Input) -> Result<Blown> {
        let fan = self.fan.checked()?.of_studio(self.full_fan_ms);
        let Timed { number, restart, seconds: Seconds(seconds), ref steps } = **layer;
        let mut left = if restart { Running::default() } else { **before };
        let turns = Artifact::new(fan.turns(number, seconds, steps, &mut left));
        Ok(Blown { percent: fan.percent(number, seconds).0, turns, left })
    }
    fn bytes(out: &Blown) -> usize {
        size_of::<Blown>() + out.turns.capacity() * size_of::<Turn>()
    }
}

impl Show for Blown {
    fn facts(&self, out: &mut Facts) {
        out.say("Fan", format!("{}%", self.percent));
        out.count("Changes on this layer", self.turns.len());
    }
}

/// Places of the turns among the moves of the plan. Studio sets the other fan and the
/// temperatures where a layer starts.
fn place(blown: &[Artifact<Blown>], script: &Script, moves: &Moves) -> Vec<LayerFan> {
    let mut complete = 0;
    let layers = blown.iter().zip(&script.layers).zip(&**moves.done);
    let layer = |((blown, layer), done): ((&Artifact<Blown>, _), &Vec<u32>)| {
        let layer: &super::motion::ScriptLayer = layer;
        let of = |mark| layer.commands.iter().position(|command| *command == Command::Mark(mark));
        let [fans, temperatures] = [Mark::Fans, Mark::Temperatures].map(of);
        let place = |turn: &Turn| {
            let next = turn.command as usize;
            FanTurn {
                before_move: next.checked_sub(1).map_or(complete, |last| done[last] as usize),
                percent: turn.percent,
                moment: if Some(next) <= fans {
                    Moment::Start
                } else if Some(next) <= temperatures {
                    Moment::BeforeTemperatures
                } else {
                    Moment::Layer
                },
            }
        };
        let turns = blown.turns.iter().map(place).collect();
        complete = done.last().map_or(complete, |&done| done as usize);
        LayerFan { number: layer.number, percent: blown.percent, turns }
    };
    layers.map(layer).collect()
}

/// The fan of each layer, for the listing and for the plan.
pub(crate) struct Fan {
    pub stage: StageView,
    pub layers: Port<Vec<Artifact<Blown>>>,
    pub plan: Port<Vec<LayerFan>>,
}

impl Fan {
    pub(crate) fn new(
        layers: &Port<Vec<Artifact<Paced>>>,
        script: &Port<Script>,
        moves: &Port<Moves>,
        fan: FanSettings,
        full_fan_ms: u32,
    ) -> Self {
        let layers = script
            .zip(layers)
            .derive("Times of layers", |(script, layers)| {
                let layer = |(layer, paced): (&super::motion::ScriptLayer, &Artifact<Paced>)| {
                    Artifact::new(Timed {
                        number: layer.number,
                        restart: layer.restart.is_some(),
                        seconds: paced.seconds,
                        steps: paced.steps.clone(),
                    })
                };
                script.layers.iter().zip(&**layers).map(layer).collect::<Vec<_>>()
            })
            .scan_items(Running::default(), Blow { fan, full_fan_ms }, |layer| layer.left);
        let plan = layers
            .zip(&script.zip(moves))
            .derive("Fan over the moves", |(blown, rest)| place(blown, &rest.0, &rest.1));
        let found = Started { script: script.clone(), layers: layers.clone() };
        Self { stage: StageView::new(&layers.node, found), layers, plan }
    }
}

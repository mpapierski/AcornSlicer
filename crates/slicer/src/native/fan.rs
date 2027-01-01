// SPDX-License-Identifier: AGPL-3.0-only
//! The part fan over Studio's layers, once it is known how long they take. The layers themselves
//! do not depend on it.
use super::motion::{Moves, Script};
use super::pace::{Paced, Started};
use super::{Facts, Show, StageView, Told};
use crate::FanSettings;
use crate::cooling::{FanTurn, LayerFan, Moment};
use pipeline::{Artifact, Port, Result, Stage};
use studio::cooling::{Running, Turn, Wish};
use studio::motion::{Command, Mark};

/// What decides on the fan of a layer.
#[derive(Hash)]
struct Timed {
    /// The first layer of an object after another: Studio no longer knows how fast the fan is.
    restart: bool,
    wish: Wish,
}

/// `GCodeEditor::write_layer_gcode()`, or why there can be none with these settings.
#[derive(Hash)]
struct Blow(Result<Told>);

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
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        self.0.as_ref().map_or_else(Clone::clone, |told| told.0.clone())
    }
    fn run(&self, (layer, before): &Self::Input) -> Result<Blown> {
        self.0.as_ref().map_err(Clone::clone)?;
        let Timed { restart, ref wish } = **layer;
        let mut left = if restart { Running::default() } else { **before };
        let turns = Artifact::new(wish.turns(&mut left));
        Ok(Blown { percent: wish.usual, turns, left })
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
        let overhangs = fan.overhang.map(|fan| format!(" · overhangs {}", fan.describe()));
        let told = fan.description() + &overhangs.unwrap_or_default();
        let blow = Blow(fan.checked().map(|_| Told(told)));
        let fan = fan.of_studio(full_fan_ms);
        let layers = script
            .zip(layers)
            .derive("Fan for the times of layers", move |(script, layers)| {
                let layer = |(layer, paced): (&super::motion::ScriptLayer, &Artifact<Paced>)| {
                    Artifact::new(Timed {
                        restart: layer.restart.is_some(),
                        wish: fan.wish(layer.number, paced.seconds.0, &paced.steps),
                    })
                };
                script.layers.iter().zip(&**layers).map(layer).collect::<Vec<_>>()
            })
            .scan_items(Running::default(), blow, |layer| layer.left);
        let plan = layers
            .zip(&script.zip(moves))
            .derive("Fan over the moves", |(blown, rest)| place(blown, &rest.0, &rest.1));
        let found = Started { script: script.clone(), layers: layers.clone() };
        Self { stage: StageView::new(&layers.node, found), layers, plan }
    }
}

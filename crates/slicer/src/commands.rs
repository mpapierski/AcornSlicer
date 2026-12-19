//! Single-tool motion body. No firmware syntax, machine procedures, or
//! scheduling decisions. Every non-filament command consumes one XYZ move.
use crate::{
    ExtrusionPlan, FilamentMove, MoveKind, Position, PrintPlan, RetractionPlan, kinematics::Feeds,
};
use pipeline::{Artifact, Result, Stage};
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Debug)]
pub enum Command {
    Travel {
        to: Position,
        feed_mm_s: f64,
    },
    Wipe {
        to: Position,
        feed_mm_s: f64,
        distance_um: u32,
    },
    Extrude {
        to: Position,
        feed_mm_s: f64,
        /// Deposited volume, independent of filament diameter.
        volume_mm3: f64,
    },
    Retract {
        distance_um: u64,
        speed_mm_s: u32,
    },
    Prime {
        distance_um: u64,
        speed_mm_s: u32,
    },
}

impl Command {
    fn filament(event: FilamentMove) -> Self {
        let distance_um = event.delta_um.unsigned_abs();
        let speed_mm_s = event.speed_mm_s;
        if event.delta_um < 0 {
            Self::Retract {
                distance_um,
                speed_mm_s,
            }
        } else {
            Self::Prime {
                distance_um,
                speed_mm_s,
            }
        }
    }
}

impl Hash for Command {
    fn hash<H: Hasher>(&self, h: &mut H) {
        std::mem::discriminant(self).hash(h);
        match self {
            Self::Wipe {
                to,
                feed_mm_s,
                distance_um,
            } => (to, feed_mm_s.to_bits(), distance_um).hash(h),
            Self::Travel { to, feed_mm_s } => (to, feed_mm_s.to_bits()).hash(h),
            Self::Extrude {
                to,
                feed_mm_s,
                volume_mm3,
            } => (to, feed_mm_s.to_bits(), volume_mm3.to_bits()).hash(h),
            Self::Retract {
                distance_um,
                speed_mm_s,
            }
            | Self::Prime {
                distance_um,
                speed_mm_s,
            } => (distance_um, speed_mm_s).hash(h),
        }
    }
}

#[derive(Hash)]
pub struct CommandStream {
    /// Required position before the first command, in plate micrometres.
    pub start: Option<Position>,
    pub steps: Vec<Command>,
}

#[derive(Hash)]
pub(crate) struct BuildCommands;
impl Stage for BuildCommands {
    type Input = (
        Artifact<(Artifact<PrintPlan>, Artifact<ExtrusionPlan>)>,
        Artifact<(Artifact<Feeds>, Artifact<RetractionPlan>)>,
    );
    type Output = CommandStream;
    const NAME: &'static str = "Commands";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Single tool · absolute XYZ · deposited mm³ · feed ceilings".into()
    }
    fn run(&self, input: &Self::Input) -> Result<CommandStream> {
        let (print, extrusion) = &*input.0;
        let (feeds, retraction) = &*input.1;
        let n = print.moves.len();
        if feeds.0.len() != n || extrusion.deposits.len() != n {
            return Err("Command inputs disagree on move count".into());
        }
        let mut wipes = retraction.wipes.iter().peekable();
        let moves = print.moves.iter().enumerate().map(|(i, m)| {
            let to = m.to;
            let feed_mm_s = feeds.0[i];
            if let Some(w) = wipes.next_if(|w| w.index == i) {
                Command::Wipe {
                    to,
                    feed_mm_s,
                    distance_um: w.distance_um,
                }
            } else if m.kind == MoveKind::Travel {
                Command::Travel { to, feed_mm_s }
            } else {
                Command::Extrude {
                    to,
                    feed_mm_s,
                    volume_mm3: extrusion.deposits[i].volume_mm3,
                }
            }
        });
        let mut commands = Vec::with_capacity(n + retraction.len());
        commands.extend(retraction.interleave(moves, Command::filament));
        if wipes.next().is_some() {
            return Err("Unmapped wipe".into());
        }
        Ok(CommandStream {
            start: print.start,
            steps: commands,
        })
    }
    fn bytes(p: &CommandStream) -> usize {
        p.steps.capacity() * size_of::<Command>()
    }
}

//! Single-tool motion body. No firmware syntax, machine procedures, or
//! scheduling decisions. Every non-filament command consumes one XYZ move.
use crate::{
    ExtrusionPlan, FilamentMove, MoveKind, Position, PrintPlan, RetractionPlan, kinematics::Feeds,
};
use pipeline::{Artifact, Result, Stage};
pub use studio::motion::Axes;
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
        distance_nm: u64,
    },
    Extrude {
        to: Position,
        feed_mm_s: f64,
        /// Deposited volume, independent of filament diameter.
        volume_mm3: f64,
    },
    Retract {
        distance_nm: u64,
        speed_mm_s: u32,
    },
    Prime {
        distance_nm: u64,
        speed_mm_s: u32,
    },
}

impl Command {
    fn filament(event: FilamentMove) -> Self {
        let distance_nm = event.delta_nm.unsigned_abs();
        let speed_mm_s = event.speed_mm_s;
        if event.delta_nm < 0 {
            Self::Retract {
                distance_nm,
                speed_mm_s,
            }
        } else {
            Self::Prime {
                distance_nm,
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
                distance_nm,
            } => (to, feed_mm_s.to_bits(), distance_nm).hash(h),
            Self::Travel { to, feed_mm_s } => (to, feed_mm_s.to_bits()).hash(h),
            Self::Extrude {
                to,
                feed_mm_s,
                volume_mm3,
            } => (to, feed_mm_s.to_bits(), volume_mm3.to_bits()).hash(h),
            Self::Retract {
                distance_nm,
                speed_mm_s,
            }
            | Self::Prime {
                distance_nm,
                speed_mm_s,
            } => (distance_nm, speed_mm_s).hash(h),
        }
    }
}

/// Moves that one G2 or G3 covers.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct Curve {
    pub moves: std::ops::Range<usize>,
    /// From the start of the first move.
    pub center_um: [i64; 2],
    pub counterclockwise: bool,
}

/// How the moves of a plan are written.
#[derive(Default, Hash)]
pub struct Notation {
    /// Coordinates on the line of each move. Without any, every line has all of them, with
    /// all their decimals and its own feed.
    pub axes: Vec<Axes>,
    pub curves: Vec<Curve>,
}

impl Notation {
    /// Whether lines leave out what they do not change, as Studio's do.
    #[must_use]
    pub fn is_terse(&self) -> bool {
        !self.axes.is_empty()
    }

    pub(crate) fn bytes(&self) -> usize {
        self.axes.capacity() * size_of::<Axes>() + self.curves.capacity() * size_of::<Curve>()
    }
}

#[derive(Hash)]
pub struct CommandStream {
    /// Required position before the first command, in plate micrometres.
    pub start: Option<Position>,
    pub steps: Vec<Command>,
    pub notation: Artifact<Notation>,
}

#[derive(Hash)]
pub(crate) struct BuildCommands;
impl Stage for BuildCommands {
    type Input = (
        Artifact<(Artifact<PrintPlan>, Artifact<ExtrusionPlan>)>,
        Artifact<(Artifact<(Artifact<Feeds>, Artifact<RetractionPlan>)>, Artifact<Notation>)>,
    );
    type Output = CommandStream;
    const NAME: &'static str = "Commands";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Single tool · absolute XYZ · deposited mm³ · feed ceilings".into()
    }
    fn run(&self, input: &Self::Input) -> Result<CommandStream> {
        let (print, extrusion) = &*input.0;
        let (rates, notation) = &*input.1;
        let (feeds, retraction) = &**rates;
        let n = print.moves.len();
        if feeds.0.len() != n || extrusion.deposits.len() != n {
            return Err("Command inputs disagree on move count".into());
        }
        if notation.is_terse() && notation.axes.len() != n {
            return Err("The notation does not cover every move".into());
        }
        let mut wipes = retraction.wipes.iter().peekable();
        let moves = print.moves.iter().enumerate().map(|(i, m)| {
            let to = m.to;
            let feed_mm_s = feeds.0[i];
            if let Some(w) = wipes.next_if(|w| w.index == i) {
                Command::Wipe {
                    to,
                    feed_mm_s,
                    distance_nm: w.distance_nm,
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
            notation: notation.clone(),
        })
    }
    fn bytes(p: &CommandStream) -> usize {
        p.steps.capacity() * size_of::<Command>()
    }
}

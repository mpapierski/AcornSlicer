//! Line-oriented G-code inspection. No printer I/O or template evaluation.
//! Coordinates are millimetres, extrusion is linear filament and F is mm/min.
mod parse;
mod state;
pub use parse::{ArcMove, Axes, Heater, Instruction, Motion, parse};
pub use state::{Dialect, Mode, State, Step};

// SPDX-License-Identifier: AGPL-3.0-only
//! `TimeProcessor::post_process()`: the lines that tell the printer how far it is.
use super::planner::Stop;
use super::read::Place;
use super::{At, Mark, duration};

/// `time_in_minutes()`: up to half a second counts as the next minute.
fn minutes(seconds: f32) -> i32 {
    ((seconds + 0.5) / 60.) as i32
}

/// `time_in_last_minute()`, as it is written.
fn last_minute(seconds: f32) -> String {
    format!("{:.2}", seconds / 60.)
}

/// `std::upper_bound()` over the stops: the first one after a time. A stop behind a move that
/// took no time stays at 0, so they need not be in order, and the steps of the search matter.
fn next_stop(stops: &[Stop], elapsed: f32) -> usize {
    let (mut first, mut count) = (0, stops.len());
    while count > 0 {
        let half = count / 2;
        if elapsed < stops[first + half].elapsed {
            count = half;
        } else {
            first += half + 1;
            count -= half + 1;
        }
    }
    first
}

/// What `post_process()` knows of a plate, and what it wrote last.
pub(super) struct Marker<'a> {
    total: f64,
    prepare: f32,
    /// Of the moves that are still to come.
    elapsed: &'a [(u32, f32)],
    stops: &'a [Stop],
    /// Percent and minutes.
    progress: (i32, i32),
    /// Minutes to the next stop.
    stop: i32,
    marks: Vec<Mark>,
}

impl<'a> Marker<'a> {
    pub fn new(total: f64, prepare: f32, elapsed: &'a [(u32, f32)], stops: &'a [Stop]) -> Self {
        let all = minutes(total as f32);
        Self { total, prepare, elapsed, stops, progress: (0, all), stop: all, marks: Vec::new() }
    }

    fn mark(&mut self, line: u32, at: At, text: String) {
        self.marks.push(Mark { line: line as usize, at, text });
    }

    pub fn run(mut self, places: &[(u32, Place)]) -> Vec<Mark> {
        // `g1_lines_counter`: it leaves out G0 and G28, which the numbers of the moves count. So
        // the marks lag behind by the moves of that kind.
        let mut moves = 0;
        for &(line, place) in places {
            match place {
                Place::Move => {
                    self.pass(line, moves);
                    moves += 1;
                }
                Place::FirstMark => self.begin(line),
                Place::LastMark => self.mark(line, At::Instead, "M73 P100 R0".into()),
                Place::Duration => {
                    let text = duration(self.total, self.prepare);
                    self.mark(line, At::Instead, text);
                }
                Place::Filament(_) | Place::StartEnds | Place::EndStarts => {}
            }
        }
        self.changes(places);
        self.marks
    }

    /// `First_Line_M73_Placeholder`
    fn begin(&mut self, line: u32) {
        let all = minutes(self.total as f32);
        self.mark(line, At::Instead, format!("M73 P0 R{all}"));
        if let Some(stop) = self.stops.first() {
            self.stop = minutes(stop.elapsed);
            self.mark(line, At::After, format!("M73 C{}", self.stop));
        }
    }

    /// `process_line_move()`
    fn pass(&mut self, line: u32, moves: u32) {
        let next = self.elapsed.partition_point(|&(id, _)| id < moves);
        self.elapsed = &self.elapsed[next..];
        let Some(&(_, elapsed)) = self.elapsed.first().filter(|&&(id, _)| id == moves) else {
            return;
        };
        let percent = (f64::from(100. * elapsed) / self.total) as i32;
        let left = minutes((self.total - f64::from(elapsed)) as f32);
        if self.progress != (percent, left) {
            self.progress = (percent, left);
            self.mark(line, At::Before, format!("M73 P{percent} R{left}"));
        }
        self.approach(line, elapsed);
    }

    /// The minutes to the next stop. The last one is in hundredths, right before the stop.
    fn approach(&mut self, line: u32, elapsed: f32) {
        let next = next_stop(self.stops, elapsed);
        let Some(stop) = self.stops.get(next) else { return };
        let left = minutes(stop.elapsed - elapsed);
        if left == self.stop {
            return;
        }
        let mut text = left.to_string();
        if left <= 0 {
            let now = last_minute(stop.elapsed - elapsed);
            let written = |text: &str| text.parse::<f64>().unwrap_or_default();
            let last = self.elapsed.get(1).is_none_or(|&(_, then)| {
                let then_left = last_minute(stop.elapsed - then);
                next_stop(self.stops, then) != next
                    || written(&now) > 0. && written(&then_left) == 0.
            });
            if !last {
                return;
            }
            if next + 1 < self.stops.len() {
                text = now;
            }
        }
        self.stop = left;
        self.mark(line, At::Before, format!("M73 C{text}"));
    }

    /// `format_M73_remain_filament_changes()`: how many changes of filament are left, behind
    /// each of them. Those in the G-code that starts and ends the machine do not count.
    fn changes(&mut self, places: &[(u32, Place)]) {
        let mut printing = false;
        let mut current = None;
        let mut changes = Vec::new();
        for &(line, place) in places {
            match place {
                Place::StartEnds => printing = true,
                Place::EndStarts => break,
                Place::Filament(id) if printing => {
                    if current.is_some_and(|current| current != id) {
                        changes.push(line);
                    }
                    current = Some(id);
                }
                _ => {}
            }
        }
        for (i, &line) in changes.iter().enumerate() {
            self.mark(line, At::After, format!("M73 E{}", changes.len() - i - 1));
        }
        self.marks.sort_by_key(|mark| mark.line);
    }
}

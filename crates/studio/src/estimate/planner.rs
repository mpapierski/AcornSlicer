// SPDX-License-Identifier: AGPL-3.0-only
//! `TimeMachine`: the firmware's queue of trapezoids, in single precision like Studio's.

/// `Planner::queue_size`: blocks that stay in the queue, since later ones may change them.
const QUEUE: usize = 64;
/// `Planner::refresh_threshold`
const REFRESH: usize = 4 * QUEUE;

/// `std::min()` and `std::max()`, which return the first number if they cannot compare.
pub(super) fn smaller(a: f32, b: f32) -> f32 {
    if b < a { b } else { a }
}

pub(super) fn larger(a: f32, b: f32) -> f32 {
    if a < b { b } else { a }
}

/// `estimated_acceleration_distance()`
fn ramp(from: f32, to: f32, acceleration: f32) -> f32 {
    if acceleration == 0. { 0. } else { (to * to - from * from) / (2. * acceleration) }
}

/// `intersection_distance()`: how far a block accelerates that never cruises.
fn peak(entry: f32, exit: f32, acceleration: f32, distance: f32) -> f32 {
    if acceleration == 0. {
        return 0.;
    }
    let (entry, exit) = (entry * entry, exit * exit);
    ((2. * acceleration).mul_add(distance, -entry) + exit) / (4. * acceleration)
}

/// `speed_from_distance()`. Backwards it is `max_allowable_speed()`: the fastest that can still
/// slow down to a speed.
pub(super) fn reached(from: f32, distance: f32, acceleration: f32) -> f32 {
    larger(0., (2. * acceleration).mul_add(distance, from * from)).sqrt()
}

/// `acceleration_time_from_distance()`
fn ramp_time(from: f32, distance: f32, acceleration: f32) -> f32 {
    if acceleration == 0. {
        return 0.;
    }
    (reached(from, distance, acceleration) - from) / acceleration
}

/// `TimeBlock` in mm and seconds. A block without a length is a change of filament.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Block {
    /// `g1_line_id`, from 1.
    pub id: u32,
    /// Before the print, in the G-code that starts the machine.
    pub preparing: bool,
    pub flush: bool,
    pub distance: f32,
    pub acceleration: f32,
    pub max_entry: f32,
    /// The speed from which it may stop.
    pub safe: f32,
    /// It reaches its speed within its length.
    pub nominal: bool,
    pub stale: bool,
    pub entry: f32,
    pub cruise: f32,
    pub exit: f32,
    pub trapezoid: Trapezoid,
}

/// In mm from the start of the block, and mm/s.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Trapezoid {
    accelerate_until: f32,
    decelerate_after: f32,
    cruise: f32,
}

impl Block {
    /// `calculate_trapezoid()`
    pub fn shape(&mut self) {
        let up = larger(0., ramp(self.entry, self.cruise, self.acceleration));
        let down = larger(0., ramp(self.cruise, self.exit, -self.acceleration));
        let level = self.distance - up - down;
        self.trapezoid = if level < 0. {
            let up = peak(self.entry, self.exit, self.acceleration, self.distance);
            let up = smaller(larger(up, 0.), self.distance);
            Trapezoid {
                accelerate_until: up,
                decelerate_after: up,
                cruise: reached(self.entry, up, self.acceleration),
            }
        } else {
            Trapezoid { accelerate_until: up, decelerate_after: up + level, cruise: self.cruise }
        };
    }

    fn time(&self) -> f32 {
        let Trapezoid { accelerate_until, decelerate_after, cruise } = self.trapezoid;
        let level = if cruise == 0. { 0. } else { (decelerate_after - accelerate_until) / cruise };
        ramp_time(self.entry, accelerate_until, self.acceleration)
            + level
            + ramp_time(cruise, self.distance - decelerate_after, -self.acceleration)
    }
}

/// `m_additional_time_buffer`: seconds that count for the first block that is still in the
/// queue, although the machine waits behind the last one. Or for the first one that flushes.
#[derive(Clone, Copy, Debug)]
struct Rest {
    seconds: f32,
    flush: bool,
}

/// `StopTime`: where the printer waits for its user.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stop {
    id: u32,
    pub elapsed: f32,
}

/// `TimeMachine`
#[derive(Debug, Default)]
pub(super) struct Planner {
    blocks: Vec<Block>,
    rests: Vec<Rest>,
    pub time: f64,
    pub prepare: f32,
    /// `g1_times_cache`: seconds since the start at the end of a move, by its number.
    pub elapsed: Vec<(u32, f32)>,
    pub stops: Vec<Stop>,
}

impl Planner {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn push(&mut self, block: Block) {
        self.blocks.push(block);
        if self.blocks.len() > REFRESH {
            self.calculate(QUEUE, 0., false);
        }
    }

    /// `process_filament_change()`: a block of its own that takes the time.
    pub fn change_filament(&mut self, id: u32, preparing: bool, seconds: f32) {
        self.blocks.push(Block { id, preparing, flush: true, ..Block::default() });
        self.wait(seconds, true);
    }

    pub fn stop(&mut self, id: u32) {
        self.stops.push(Stop { id, elapsed: 0. });
        self.wait(0., false);
    }

    /// `simulate_st_synchronize()`, and with no time also `finalize()`.
    pub fn wait(&mut self, seconds: f32, flush: bool) {
        self.calculate(0, seconds, flush);
    }

    /// `calculate_time()`. A single block waits for the next one, even at the end.
    fn calculate(&mut self, keep: usize, seconds: f32, flush: bool) {
        if seconds > 0. {
            self.rest(Rest { seconds, flush });
        }
        if self.blocks.len() < 2 {
            return;
        }
        self.plan();
        let blocks = std::mem::take(&mut self.blocks);
        let (done, kept) = blocks.split_at(blocks.len() - keep);
        let mut rests = std::mem::take(&mut self.rests).into_iter().peekable();
        for block in done {
            let mut time = block.time();
            if let Some(rest) = rests.next_if(|rest| !rest.flush || block.flush) {
                time += rest.seconds;
            }
            self.count(block, time);
        }
        self.rests.extend(rests);
        self.blocks.extend_from_slice(kept);
    }

    /// `merge_adjacent_addtional_time_blocks()`
    fn rest(&mut self, rest: Rest) {
        match self.rests.last_mut() {
            Some(last) if last.flush == rest.flush => last.seconds += rest.seconds,
            _ => self.rests.push(rest),
        }
    }

    /// The forward and the reverse pass, then `recalculate_trapezoids()`.
    fn plan(&mut self) {
        for i in 1..self.blocks.len() {
            let before = self.blocks[i - 1];
            let block = &mut self.blocks[i];
            if !before.nominal && before.entry < block.entry {
                let entry = reached(before.entry, before.distance, before.acceleration);
                let entry = smaller(block.entry, entry);
                block.stale |= entry != block.entry;
                block.entry = entry;
            }
        }
        for i in (1..self.blocks.len()).rev() {
            let next = self.blocks[i].entry;
            let block = &mut self.blocks[i - 1];
            if block.entry != block.max_entry {
                block.entry = block.max_entry;
                if !block.nominal && block.max_entry > next {
                    let entry = reached(next, block.distance, block.acceleration);
                    block.entry = smaller(block.max_entry, entry);
                }
                block.stale = true;
            }
        }
        for i in 1..self.blocks.len() {
            let next = self.blocks[i];
            let block = &mut self.blocks[i - 1];
            if block.stale || next.stale {
                block.exit = next.entry;
                block.shape();
                block.stale = false;
            }
        }
        if let Some(last) = self.blocks.last_mut() {
            last.exit = last.safe;
            last.shape();
            last.stale = false;
        }
    }

    fn count(&mut self, block: &Block, time: f32) {
        self.time += f64::from(time);
        if block.preparing {
            self.prepare += time;
        }
        let elapsed = self.time as f32;
        match self.elapsed.last_mut() {
            Some((id, last)) if *id == block.id => *last = elapsed,
            _ => self.elapsed.push((block.id, elapsed)),
        }
        let stop = self.stops.partition_point(|stop| stop.id < block.id);
        if let Some(stop) = self.stops.get_mut(stop).filter(|stop| stop.id == block.id) {
            stop.elapsed = elapsed;
        }
    }
}

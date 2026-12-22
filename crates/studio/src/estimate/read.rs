// SPDX-License-Identifier: AGPL-3.0-only
//! What lines of G-code mean for the time: `GCodeReader::parse_line()` and the commands and
//! tags that `GCodeProcessor` registers. No line depends on another one here, so parts of a
//! listing can be read apart and joined.

pub(super) const X: usize = 0;
pub(super) const Y: usize = 1;
pub(super) const Z: usize = 2;
pub(super) const E: usize = 3;
pub(super) const F: usize = 4;
pub(super) const I: usize = 5;
pub(super) const J: usize = 6;
pub(super) const P: usize = 7;
const LETTERS: [char; 8] = ['X', 'Y', 'Z', 'E', 'F', 'I', 'J', 'P'];
/// `UNKNOWN_AXIS`: any other capital letter with a number.
const OTHER: usize = 8;

/// 1 mm/min in mm/s, `MMMIN_TO_MMSEC`.
pub(super) const PER_MINUTE: f32 = 1. / 60.;
/// `process_M191()`: warming a chamber to more than 40 °C takes this long.
const CHAMBER_SECONDS: f32 = 720.;

/// `GCodeLine`: the numbers of a line by their axis.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Words {
    seen: u16,
    values: [f32; 8],
}

impl Words {
    /// `parse_line_internal()`: a word counts if all of it is a letter and a number.
    fn of(arguments: &str) -> Self {
        let mut words = Self::default();
        for word in tokens(arguments) {
            let letter = word.chars().next().unwrap_or_default();
            let known = LETTERS.iter().position(|&l| l == letter);
            let other = letter.is_ascii_uppercase().then_some(OTHER);
            let Some(axis) = known.or(other) else { continue };
            let number = &word[1..];
            // `from_chars()` takes no plus sign.
            let Ok(value) = number.parse::<f64>() else { continue };
            if !number.starts_with('+') {
                words.seen |= 1 << axis;
                if axis != OTHER {
                    words.values[axis] = value as f32;
                }
            }
        }
        words
    }

    /// `process_G28()`: a move to zero of the axes that the line names, or of all three.
    fn home(arguments: &str) -> Self {
        let named = [X, Y, Z].map(|axis| has(arguments, LETTERS[axis]));
        let all = !named.contains(&true);
        let mut words = Self::default();
        for (axis, named) in named.into_iter().enumerate() {
            words.seen |= u16::from(all || named) << axis;
        }
        words
    }

    pub(super) fn get(&self, axis: usize) -> Option<f32> {
        (self.seen >> axis & 1 == 1).then(|| self.values[axis])
    }

    pub(super) fn other(&self) -> bool {
        self.seen >> OTHER & 1 == 1
    }

    fn axes(&self) -> [Option<f32>; 4] {
        [X, Y, Z, E].map(|axis| self.get(axis))
    }
}

/// `ExtrusionRole`, as far as times differ.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Role {
    OuterWall,
    OverhangWall,
    Custom,
    Flush,
    #[default]
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Command {
    Move(Words),
    Arc { ccw: bool, words: Words },
    /// `simulate_st_synchronize()`: the queue runs empty, and the machine rests for some
    /// seconds. They count for the first block of that queue, or the first one that flushes.
    Wait { seconds: f32, flush: bool },
    /// G29, and whether the lines after it are those of a print that levels the bed.
    Level,
    Leveling(bool),
    Inches(bool),
    Relative(bool),
    RelativeFilament(bool),
    /// G92
    Position(Words),
    /// M132: the axes whose origin is zero again.
    Origin([bool; 4]),
    /// By axis: M201 and M203.
    MaxAcceleration([Option<f32>; 4]),
    MaxSpeed([Option<f32>; 4]),
    /// M205 and M566: by axis, and the lowest speeds with and without extrusion.
    Jerk { axes: [Option<f32>; 4], slowest: [Option<f32>; 2] },
    /// M204: printing, retracting and travelling.
    Acceleration([Option<f32>; 3]),
    /// M221
    ExtrudeFactor(f32),
    /// `process_filament_change()`. A line that names a nozzle is never skipped.
    Filament { id: u8, nozzle: bool },
    /// M702 C
    Unload,
    Tag(Tag),
    /// The printer stops here, for a colour change only if it prints with this filament.
    Stop { filament: Option<u8> },
    /// `store_move_vertex()` of what is no move.
    Vertex,
}

/// Comments that say what the lines after them do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Tag {
    /// `FEATURE`
    Role(Role),
    Wipe(bool),
    Flush(bool),
    /// `CHANGE_LAYER`
    Layer,
    /// `Z_HEIGHT` and `LAYER_HEIGHT`
    PrintZ(f32),
    Height(f32),
}

/// What `post_process()` looks for when it reads the listing again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// G1, G2 or G3. Unlike the first reading, this one does not count G0 and G28.
    Move,
    Filament(u8),
    StartEnds,
    EndStarts,
    FirstMark,
    LastMark,
    Duration,
}

/// The lines of a listing, or of a part of one, that decide times and marks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub(super) lines: u32,
    pub(super) commands: Vec<Command>,
    pub(super) places: Vec<(u32, Place)>,
}

impl Listing {
    /// Reads lines without their line ends.
    pub fn read<'a>(lines: impl IntoIterator<Item = &'a str>) -> Self {
        let mut listing = Self::default();
        for line in lines {
            listing.commands.extend(command(line));
            listing.places.extend(place(line).map(|place| (listing.lines, place)));
            listing.lines += 1;
        }
        listing
    }

    /// Adds the lines that follow.
    pub fn extend(&mut self, next: &Self) {
        let before = self.lines;
        self.commands.extend_from_slice(&next.commands);
        self.places.extend(next.places.iter().map(|&(line, place)| (before + line, place)));
        self.lines += next.lines;
    }

    #[must_use]
    pub fn bytes(&self) -> usize {
        self.commands.capacity() * size_of::<Command>()
            + self.places.capacity() * size_of::<(u32, Place)>()
    }
}

fn blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// The words up to the comment.
fn tokens(arguments: &str) -> impl Iterator<Item = &str> {
    let code = arguments.split(';').next().unwrap_or_default();
    code.split(blank).filter(|word| !word.is_empty())
}

/// `cmd()`, and what follows it.
fn split(line: &str) -> (&str, &str) {
    let line = line.trim_start_matches(blank);
    line.split_at(line.find(|c| blank(c) || c == ';').unwrap_or(line.len()))
}

/// `has(char)`: any word with this letter, with or without a number.
fn has(arguments: &str, letter: char) -> bool {
    tokens(arguments).any(|word| word.starts_with(letter))
}

/// `has_value()`. `strtod()` skips the space behind a lone letter, and leaves zero where no
/// number follows: `M221 S` stops the flow, although the printer saves its state.
fn value(arguments: &str, letter: char) -> Option<f32> {
    let mut words = tokens(arguments).peekable();
    while let Some(word) = words.next() {
        let Some(mut number) = word.strip_prefix(letter) else { continue };
        if number.is_empty() {
            number = words.peek().copied().unwrap_or_default();
            if leading(number).is_empty() {
                return Some(0.);
            }
        }
        if let Ok(value) = number.parse::<f64>() {
            return Some(value as f32);
        }
    }
    None
}

/// The decimal number that a text starts with.
fn leading(text: &str) -> &str {
    let digits = |from: usize| {
        let rest = &text.as_bytes()[from..];
        from + rest.iter().take_while(|c| c.is_ascii_digit()).count()
    };
    let sign = usize::from(text.starts_with(['+', '-']));
    let whole = digits(sign);
    let fraction = if text[whole..].starts_with('.') { digits(whole + 1) } else { whole };
    if whole == sign && fraction <= whole + 1 {
        return "";
    }
    if text[fraction..].starts_with(['e', 'E']) {
        let sign = usize::from(text[fraction + 1..].starts_with(['+', '-']));
        let end = digits(fraction + 1 + sign);
        if end > fraction + 1 + sign {
            return &text[..end];
        }
    }
    &text[..fraction]
}

/// `istringstream >> int` for the number of a filament. 255 and above are signals.
fn filament(text: &str) -> Option<u8> {
    let text = text.trim_start();
    let sign = usize::from(text.starts_with(['+', '-']));
    let digits = text[sign..].bytes().take_while(u8::is_ascii_digit).count();
    let id = text[..sign + digits].parse::<i32>().ok()?;
    u8::try_from(id).ok().filter(|&id| id < 255)
}

/// `process_gcode_line()`: commands are written in capitals or in small letters throughout.
fn command(line: &str) -> Option<Command> {
    let (name, arguments) = split(line);
    if name.len() < 2 {
        return line.strip_prefix(';').filter(|comment| comment.len() > 1).and_then(comment);
    }
    if name.starts_with(['T', 't']) {
        return tool(name, arguments);
    }
    let small = name.to_ascii_lowercase();
    if name != small && name != name.to_ascii_uppercase() {
        return None;
    }
    let number = |letter| value(arguments, letter);
    let words = || Words::of(arguments);
    let wait = |seconds| Command::Wait { seconds, flush: false };
    Some(match small.as_str() {
        "g0" | "g1" => Command::Move(words()),
        "g2" | "g3" => Command::Arc { ccw: small == "g3", words: words() },
        "g4" | "m400" => wait(pause(arguments)?),
        "g10" | "g11" | "g22" | "g23" => Command::Vertex,
        "g20" | "g21" => Command::Inches(small == "g20"),
        "g28" => Command::Move(Words::home(arguments)),
        "g29" => Command::Level,
        "g90" | "g91" => Command::Relative(small == "g91"),
        "g92" => Command::Position(words()),
        "m1" => wait(0.),
        "m82" | "m83" => Command::RelativeFilament(small == "m83"),
        "m132" => Command::Origin(['X', 'Y', 'Z', 'E'].map(|axis| has(arguments, axis))),
        "m191" => number('S').filter(|&heat| heat > 40.).map(|_| wait(CHAMBER_SECONDS))?,
        "m201" => Command::MaxAcceleration(words().axes()),
        "m203" => Command::MaxSpeed(words().axes()),
        "m204" => Command::Acceleration(match number('S') {
            Some(value) => [Some(value), number('T'), Some(value)],
            None => ['P', 'R', 'T'].map(number),
        }),
        "m205" => {
            let [x, y, z, e] = words().axes();
            Command::Jerk { axes: [x, y.or(x), z, e], slowest: ['S', 'T'].map(number) }
        }
        "m221" if number('T').is_none() => Command::ExtrudeFactor(number('S')? * 0.01),
        "m566" => {
            let axes = words().axes().map(|jerk| jerk.map(|jerk| jerk * PER_MINUTE));
            Command::Jerk { axes, slowest: [None; 2] }
        }
        "m622" => number('J').filter(|flag| flag.round() == 1.).map(|_| Command::Leveling(true))?,
        "m623" => Command::Leveling(false),
        "m702" if has(arguments, 'C') => Command::Unload,
        "m1020" => next_filament(line, arguments)?,
        // Without a role it is the time of a flush, as in older G-code.
        "sync" => {
            let flush = number('R').is_none_or(|role| role.round() == 1.);
            Command::Wait { seconds: number('T')?, flush }
        }
        _ => return None,
    })
}

/// G4 and M400: S in seconds, or else P in milliseconds.
fn pause(arguments: &str) -> Option<f32> {
    value(arguments, 'S').or_else(|| {
        value(arguments, 'P').map(|milliseconds| (f64::from(milliseconds) * 0.001) as f32)
    })
}

/// H names a nozzle, and -1 none.
fn named_nozzle(arguments: &str) -> bool {
    value(arguments, 'H').is_some_and(|nozzle| nozzle as i32 != -1)
}

/// `process_T()`: T255, T1000 and other high numbers are signals and take no time.
fn tool(name: &str, arguments: &str) -> Option<Command> {
    let number = &name[1..];
    let id = number.parse::<u8>().ok().filter(|&id| id < 255 && !number.starts_with('+'))?;
    Some(Command::Filament { id, nozzle: named_nozzle(arguments) })
}

/// `process_M1020()`: S or a number with one more character in front.
fn next_filament(line: &str, arguments: &str) -> Option<Command> {
    let id = match value(arguments, 'S') {
        Some(id) => u8::try_from(id as i32).ok().filter(|&id| id < 255)?,
        None => filament(line.get(7..)?)?,
    };
    Some(Command::Filament { id, nozzle: named_nozzle(arguments) })
}

/// `process_tags()`. A tag starts right behind the semicolon.
fn comment(text: &str) -> Option<Command> {
    if text.starts_with(" COLOR_CHANGE") {
        let tool = text.split(',').filter(|part| !part.is_empty()).nth(1);
        let id = tool.and_then(|tool| tool.strip_prefix('T')).map_or(Ok(0), str::parse);
        return id.ok().map(|id| Command::Stop { filament: Some(id) });
    }
    match text {
        " PAUSE_PRINTING" => Some(Command::Stop { filament: None }),
        " CUSTOM_GCODE" => Some(Command::Vertex),
        _ => tag(text).map(Command::Tag),
    }
}

fn tag(text: &str) -> Option<Tag> {
    let starts = |tags: [&str; 2]| tags.iter().any(|tag| text.starts_with(tag));
    if let Some(role) = text.strip_prefix(" FEATURE: ") {
        return Some(Tag::Role(match role {
            "Outer wall" => Role::OuterWall,
            "Overhang wall" => Role::OverhangWall,
            "Custom" => Role::Custom,
            "Flush" => Role::Flush,
            _ => Role::Other,
        }));
    }
    if let Some(z) = text.strip_prefix(" Z_HEIGHT:") {
        return Some(Tag::PrintZ(leading(z.trim_start()).parse().unwrap_or_default()));
    }
    if let Some(height) = text.strip_prefix(" LAYER_HEIGHT: ") {
        return Some(Tag::Height(leading(height).parse::<f64>().unwrap_or_default() as f32));
    }
    let wipe = text.starts_with(" WIPE_START");
    if wipe || text.starts_with(" WIPE_END") {
        return Some(Tag::Wipe(wipe));
    }
    let flush = starts([" FLUSH_START", " VFLUSH_START"]);
    if flush || starts([" FLUSH_END", " VFLUSH_END"]) {
        return Some(Tag::Flush(flush));
    }
    (text == " CHANGE_LAYER").then_some(Tag::Layer)
}

/// `post_process()`: only capitals count here.
fn place(line: &str) -> Option<Place> {
    match line {
        ";_GP_FIRST_LINE_M73_PLACEHOLDER" => return Some(Place::FirstMark),
        ";_GP_LAST_LINE_M73_PLACEHOLDER" => return Some(Place::LastMark),
        ";_GP_ESTIMATED_PRINTING_TIME_PLACEHOLDER" => return Some(Place::Duration),
        "; MACHINE_START_GCODE_END" => return Some(Place::StartEnds),
        "; MACHINE_END_GCODE_START" => return Some(Place::EndStarts),
        _ => {}
    }
    if matches!(split(line).0, "G1" | "G2" | "G3") {
        return Some(Place::Move);
    }
    let line = line.trim_start_matches(blank);
    let id = if line.starts_with("M1020") {
        line.split_once('S').map(|(_, id)| id)
    } else {
        line.strip_prefix('T').or(line.strip_prefix(";VT"))
    };
    id.and_then(filament).map(Place::Filament)
}

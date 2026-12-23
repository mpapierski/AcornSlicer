use std::borrow::Cow;

pub type Axes = [Option<f64>; 3];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    pub xyz: Axes,
    pub e: Option<f64>,
    pub feed: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArcMove {
    pub clockwise: bool,
    pub center_offset: [f64; 2],
    pub turns: u16,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heater {
    Nozzle,
    Bed,
}

/// Complete forms used by the legacy Marlin X1C motion profile. A
/// partial or different dialect form must not silently replace all axes.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Control {
    AxisAcceleration([u32; 4]),
    AxisVelocity([u32; 4]),
    JerkHundredths([u32; 4]),
    Acceleration { print: u32, retract: u32, travel: u32 },
    SharedAcceleration(u32),
}

/// What Bambu Lab's printers have to know to leave out objects that failed. Each object of the
/// plate has a bit. The lines do nothing else.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Objects {
    /// `M624` and `M625`, around what is printed for some of them.
    Start(u64),
    Stop,
    /// `M639`
    Remaining(u64),
}

/// One entry per physical source line, including blank lines and comments.
/// Opaque and malformed instructions keep the original text for diagnostics.
#[derive(Clone, Debug, PartialEq)]
pub enum Instruction {
    Empty,
    Linear { rapid: bool, motion: Motion },
    Arc { arc: ArcMove, motion: Motion },
    SetPosition { xyz: Axes, e: Option<f64> },
    Home([bool; 3]),
    Millimetres(bool),
    AbsoluteXyz(bool),
    AbsoluteE(bool),
    Temperature { heater: Heater, target: f64, wait: bool },
    HeatersOff,
    Fan { channel: u8, pwm: u8 },
    Tool(u16),
    DwellMs(f64),
    Finish,
    Progress,
    Control(Control),
    Motors(bool),
    Plane(u8),
    Objects(Objects),
    Unknown(String),
    Invalid(String),
}

fn comments(s: &str) -> Option<Cow<'_, str>> {
    let code = s.split(';').next()?.trim();
    if !code.contains('(') {
        return Some(Cow::Borrowed(code));
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some((before, after)) = rest.split_once('(') {
        if let Some((end, _)) = before.split_once(';') {
            out.push_str(end);
            return Some(Cow::Owned(out));
        }
        out.push_str(before);
        out.push(' ');
        rest = after.split_once(')')?.1;
    }
    out.push_str(rest.split(';').next()?);
    Some(Cow::Owned(out))
}

fn finite(text: &str) -> Option<f64> {
    text.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && v.abs() <= 1e9)
}

#[derive(Default)]
struct Words {
    fields: [Option<f64>; 26],
    mask: u32,
}
impl Words {
    fn get(&self, key: u8) -> Option<f64> {
        self.fields[(key - b'A') as usize]
    }
    fn has(&self, key: u8) -> bool {
        self.mask & (1 << (key - b'A')) != 0
    }
    fn only(&self, allowed: &[u8]) -> bool {
        let mask = allowed.iter().fold(0u32, |mask, k| mask | (1 << (k - b'A')));
        self.mask & !mask == 0
    }
    fn xyz(&self) -> Axes {
        [self.get(b'X'), self.get(b'Y'), self.get(b'Z')]
    }
    fn read(mut rest: &str, home: bool) -> Option<Self> {
        let mut words = Self::default();
        while !rest.is_empty() {
            let key = rest.as_bytes()[0].to_ascii_uppercase();
            if !key.is_ascii_uppercase() || words.has(key) {
                return None;
            }
            rest = rest[1..].trim_start();
            // Exponents would make compact X1E2 ambiguous.
            let n = rest
                .bytes()
                .take_while(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.'))
                .count();
            let v = if home && n == 0 && b"XYZ".contains(&key) {
                0.
            } else {
                finite(&rest[..n])?
            };
            words.fields[(key - b'A') as usize] = Some(v);
            words.mask |= 1 << (key - b'A');
            rest = rest[n..].trim_start();
        }
        Some(words)
    }
}

/// Eight bytes, the lowest first.
fn base64(text: &str) -> Option<u64> {
    let digits = text.strip_suffix('=').filter(|digits| digits.len() == 11)?;
    let mut bits = 0u128;
    for digit in digits.bytes() {
        let value = match digit {
            b'A'..=b'Z' => digit - b'A',
            b'a'..=b'z' => digit - b'a' + 26,
            b'0'..=b'9' => digit - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u128::from(value);
    }
    (bits & 3 == 0).then_some(((bits >> 2) as u64).swap_bytes())
}

fn klipper(code: &str) -> Option<Instruction> {
    let mut heater = None;
    let mut target = None;
    for arg in code.split_whitespace().skip(1) {
        let (key, value) = arg.split_once('=')?;
        match key {
            "HEATER" => {
                heater = Some(match value {
                    "extruder" => Heater::Nozzle,
                    "heater_bed" => Heater::Bed,
                    _ => return Some(Instruction::Unknown(code.into())),
                })
            }
            "TARGET" => target = finite(value),
            _ => return None,
        }
    }
    Some(Instruction::Temperature {
        heater: heater?,
        target: target?,
        wait: false,
    })
}

fn decode(code: &str) -> Option<Instruction> {
    use Instruction::*;
    if code.is_empty() {
        return Some(Empty);
    }
    if code == "TURN_OFF_HEATERS" {
        return Some(HeatersOff);
    }
    if code.split_whitespace().next() == Some("SET_HEATER_TEMPERATURE") {
        return klipper(code);
    }
    let letter = code.as_bytes()[0].to_ascii_uppercase();
    let unknown = || Unknown(code.into());
    if !matches!(letter, b'G' | b'M' | b'T') {
        return Some(unknown());
    }
    let digits = code[1..].bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || code.as_bytes().get(digits + 1) == Some(&b'.') {
        return Some(unknown());
    }
    let number: u16 = code[1..=digits].parse().ok()?;
    let rest = code[1 + digits..].trim();
    let command = (letter, number);
    // Studio marks the temperatures that it sets between layers.
    let rest = match command {
        (b'M', 104) => rest.strip_prefix("M ").unwrap_or(rest),
        _ => rest,
    };
    match command {
        (b'T', 0..=254) if rest.is_empty() => return Some(Tool(number)),
        (b'M', 17 | 18 | 84) if rest.is_empty() => return Some(Motors(number == 17)),
        (b'M', 625) if rest.is_empty() => return Some(Objects(self::Objects::Stop)),
        (b'M', 624 | 639) => {
            let of = if number == 624 { self::Objects::Start } else { self::Objects::Remaining };
            return Some(base64(rest).map_or_else(unknown, |bits| Objects(of(bits))));
        }
        (b'G', 0..=4 | 17..=21 | 28 | 90..=92)
        | (b'M', 73 | 82 | 83 | 104 | 106 | 107 | 109 | 140 | 190 | 201 | 203..=205 | 400) => {}
        _ => return Some(unknown()),
    }
    let words = Words::read(rest, command == (b'G', 28))?;
    let w = |key| words.get(key);
    let flag = |key| words.has(key);
    let uint = |key, default| {
        let n = w(key).unwrap_or(default);
        (n.fract() == 0. && (0.0..=65535.).contains(&n)).then_some(n as u16)
    };
    Some(match command {
        (b'G', 0..=3) => {
            let motion = Motion {
                xyz: words.xyz(),
                e: w(b'E'),
                feed: w(b'F'),
            };
            if motion.feed.is_some_and(|v| v <= 0.) || flag(b'G') || flag(b'M') {
                return None;
            }
            if !words.only(if number <= 1 { b"XYZEF" } else { b"XYZEFIJP" }) {
                return Some(unknown());
            }
            if number <= 1 {
                if motion == Motion::default() {
                    return None;
                }
                Linear {
                    rapid: number == 0,
                    motion,
                }
            } else {
                let center_offset = [w(b'I').unwrap_or(0.), w(b'J').unwrap_or(0.)];
                if center_offset == [0., 0.] {
                    return None;
                }
                let turns = uint(b'P', 1.)?;
                if turns == 0 {
                    return None;
                }
                Arc {
                    motion,
                    arc: ArcMove {
                        clockwise: number == 2,
                        center_offset,
                        turns,
                    },
                }
            }
        }
        (b'G', 4) if words.only(b"PS") => {
            let time = w(b'P').or_else(|| w(b'S').map(|s| s * 1000.))?;
            if time < 0. {
                return None;
            }
            DwellMs(time)
        }
        (b'G', 17..=19) if rest.is_empty() => Plane(number as u8),
        (b'G', 20 | 21) if rest.is_empty() => Millimetres(number == 21),
        (b'G', 28) if words.only(b"XYZPT") => {
            let axes = [flag(b'X'), flag(b'Y'), flag(b'Z')];
            Home(if axes.contains(&true) { axes } else { [true; 3] })
        }
        (b'G', 90 | 91) if rest.is_empty() => AbsoluteXyz(number == 90),
        (b'G', 92) if rest.is_empty() => SetPosition {
            xyz: [Some(0.); 3],
            e: Some(0.),
        },
        (b'G', 92) if words.only(b"XYZE") => SetPosition {
            xyz: words.xyz(),
            e: w(b'E'),
        },
        (b'M', 73) if words.only(b"PQRSL") && !rest.is_empty() => Progress,
        (b'M', 82 | 83) if rest.is_empty() => AbsoluteE(number == 82),
        (b'M', 104 | 109 | 140 | 190) => {
            if !words.only(b"SR") {
                return Some(unknown());
            }
            Temperature {
                heater: if number < 140 { Heater::Nozzle } else { Heater::Bed },
                target: w(b'S').or_else(|| w(b'R'))?,
                wait: matches!(number, 109 | 190),
            }
        }
        (b'M', 106 | 107) if words.only(b"PS") => {
            let channel = uint(b'P', 0.)?;
            if channel >= 4 {
                return Some(unknown());
            }
            // Marlin reads the whole part.
            let pwm = if number == 107 { 0. } else { w(b'S').unwrap_or(255.) };
            let pwm = (0.0..256.).contains(&pwm).then_some(pwm as u8)?;
            Fan {
                channel: channel as u8,
                pwm,
            }
        }
        (b'M', 201 | 203..=205) => {
            use crate::Control as C;
            let number_at = |key, scale: f64| {
                let v = w(key)? * scale;
                (v >= 0. && v <= f64::from(u32::MAX) && (v - v.round()).abs() < 1e-7)
                    .then_some(v.round() as u32)
            };
            let positive = |key| number_at(key, 1.).filter(|&v| v > 0);
            let xyze = |scale| {
                Some([
                    number_at(b'X', scale)?,
                    number_at(b'Y', scale)?,
                    number_at(b'Z', scale)?,
                    number_at(b'E', scale)?,
                ])
            };
            let command = match number {
                204 if words.only(b"S") => C::SharedAcceleration(positive(b'S')?),
                204 if words.only(b"PRT") && b"PRT".iter().all(|&k| flag(k)) => C::Acceleration {
                    print: positive(b'P')?,
                    retract: positive(b'R')?,
                    travel: positive(b'T')?,
                },
                201 | 203 | 205 if words.only(b"XYZE") && b"XYZE".iter().all(|&k| flag(k)) => {
                    let values = xyze(if number == 205 { 100. } else { 1. })?;
                    if number != 205 && values.contains(&0) {
                        return None;
                    }
                    match number {
                        201 => C::AxisAcceleration(values),
                        203 => C::AxisVelocity(values),
                        _ => C::JerkHundredths(values),
                    }
                }
                _ => return Some(unknown()),
            };
            Control(command)
        }
        (b'M', 400) if rest.is_empty() => Finish,
        _ => unknown(),
    })
}

pub fn parse(line: &str) -> Instruction {
    let mut instruction = comments(line)
        .and_then(|code| decode(code.trim()))
        .unwrap_or_else(|| Instruction::Invalid(line.into()));
    if let Instruction::Unknown(text) = &mut instruction
        && text != line
    {
        *text = line.into();
    }
    instruction
}

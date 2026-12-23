// SPDX-License-Identifier: AGPL-3.0-only
//! Labels around the objects of a plate, so that the printer can leave out one that failed:
//! Bambu Studio v02.09.02.62, src/libslic3r/GCode.cpp (`_encode_label_ids_to_base64()`,
//! `_remaining_objects_gcode()`, `generate_timelapse_gcode()` and `process_layer()`), with the
//! ids of ObjectID.hpp as src/BambuStudio.cpp loads a plate (Bambu Lab and contributors).
use std::fmt::{self, Display, Formatter};

/// `get_labeled_id()` of an object, by its place on a plate with so many. One counter gives an
/// id to all that a model owns, and to more each time that a model moves in memory. This is
/// what it has reached if Studio's command line reads a file for every object.
///
/// - Two models (2 ids each), the object (3), its volume (7) and its instance (1) take 15.
/// - The model moves out of the function that reads it and into a list: 2 more.
/// - The list doubles when it is full, which moves the models that it has.
/// - Several models become a new one (2), and each object a copy (11), whose 10th id is that
///   of the instance.
#[must_use]
pub fn label(count: u32, slot: u32) -> u32 {
    match count {
        ..=1 => 15,
        _ => 17 * count + (count.next_power_of_two() - 1) + 2 + 11 * slot + 10,
    }
}

/// Some of the objects of a plate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Objects {
    /// How many the plate has.
    pub count: u32,
    /// One for each, from the lowest, in the order of their ids.
    pub bits: u64,
}

impl Objects {
    /// `m_enable_label_object`: nothing to leave out on a plate with one object, and the
    /// command has room for 64.
    #[must_use]
    pub fn all(count: u32) -> Option<Self> {
        (2..=64).contains(&count).then(|| Self { count, bits: u64::MAX >> (64 - count) })
    }

    #[must_use]
    pub fn only(self, slots: impl IntoIterator<Item = u32>) -> Self {
        let bits = slots.into_iter().fold(0, |bits, slot| bits | 1 << slot);
        Self { bits: self.bits & bits, ..self }
    }

    #[must_use]
    pub fn none(self) -> Self {
        Self { bits: 0, ..self }
    }

    pub fn slots(self) -> impl Iterator<Item = u32> {
        (0..self.count).filter(move |slot| self.bits >> slot & 1 == 1)
    }

    /// `encodeBase64()`: eight bytes from the lowest.
    fn base64(self) -> String {
        const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bits = u128::from(self.bits.swap_bytes()) << 2;
        let digit = |i: u32| char::from(DIGITS[(bits >> (60 - 6 * i)) as usize & 63]);
        (0..11).map(digit).chain(['=']).collect()
    }
}

/// Their ids.
impl Display for Objects {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        for (i, slot) in self.slots().enumerate() {
            write!(f, "{}{}", if i > 0 { "," } else { "" }, label(self.count, slot))?;
        }
        Ok(())
    }
}

/// A comment and the command for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Label {
    /// The objects that are not finished.
    Remaining(Objects),
    /// Around the paths of one object.
    Start(Objects),
    Stop(Objects),
    /// Around the picture for a time lapse: all that a layer prints, with its number.
    LayerStart(u32, Objects),
    LayerStop(u32, Objects),
}

impl Display for Label {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Self::Remaining(o) => write!(f, "; remaining object ids: {o}\nM639 {}", o.base64()),
            Self::Start(o) => {
                write!(f, "; start printing object, unique label id: {o}\nM624 {}", o.base64())
            }
            Self::Stop(o) => write!(f, "; stop printing object, unique label id: {o}\nM625"),
            Self::LayerStart(n, o) => {
                write!(f, "; object ids of layer {n} start: {o}\nM624 {}", o.base64())
            }
            Self::LayerStop(n, o) => write!(f, "; object ids of this layer{n} end: {o}\nM625"),
        }
    }
}

/// What a layer tells the printer about the objects of a plate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerObjects {
    /// Counted from one, among the layers that have paths.
    pub number: u32,
    pub printed: Objects,
    /// Those that are not finished, if others were on the layers before.
    pub remaining: Option<Objects>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read off listings of the installed Bambu Studio with 1, 2, 3 and 5 parts, and off those
    /// of the oracle with 8 and 9.
    #[test]
    fn ids_are_those_of_the_command_line() {
        assert_eq!(label(1, 0), 15);
        assert_eq!([0, 1].map(|i| label(2, i)), [47, 58]);
        assert_eq!([0, 1, 2].map(|i| label(3, i)), [66, 77, 88]);
        assert_eq!([0, 4].map(|i| label(5, i)), [104, 148]);
        assert_eq!([label(8, 7), label(9, 0)], [232, 180]);
    }

    #[test]
    fn labels_are_written_as_in_studio() {
        let all = Objects::all(2).unwrap();
        let text = |label: Label| label.to_string();
        assert_eq!(text(Label::Remaining(all)), "; remaining object ids: 47,58\nM639 AwAAAAAAAAA=");
        assert_eq!(text(Label::Remaining(all.none())), "; remaining object ids: \nM639 AAAAAAAAAAA=");
        let start = "; start printing object, unique label id: 58\nM624 AgAAAAAAAAA=";
        assert_eq!(text(Label::Start(all.only([1]))), start);
        assert_eq!(text(Label::Stop(all.only([1]))), "; stop printing object, unique label id: 58\nM625");
        let start = "; object ids of layer 3 start: 47,58\nM624 AwAAAAAAAAA=";
        assert_eq!(text(Label::LayerStart(3, all)), start);
        assert_eq!(text(Label::LayerStop(3, all)), "; object ids of this layer3 end: 47,58\nM625");
    }

    #[test]
    fn every_object_has_a_bit() {
        assert_eq!((Objects::all(1), Objects::all(65)), (None, None));
        let all = Objects::all(64).unwrap();
        assert_eq!((all.bits, all.base64().as_str()), (u64::MAX, "//////////8="));
        assert_eq!(all.only([63]).base64(), "AAAAAAAAAIA=");
        assert_eq!(all.only([0, 40]).slots().collect::<Vec<_>>(), [0, 40]);
    }
}

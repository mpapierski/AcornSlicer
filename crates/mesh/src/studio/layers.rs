// SPDX-License-Identifier: AGPL-3.0-only
//! The layers of an object: Bambu Studio v02.09.02.62, `generate_object_layers()`
//! (src/libslic3r/Slicing.cpp; Prusa Research, Bambu Lab and contributors) for one layer
//! height all the way up.

/// The top of every layer in millimetres, adding up as Studio does. A layer belongs to the
/// object if its middle is below `top`; the first one always does.
#[must_use]
pub fn layer_tops(first: f64, height: f64, top: f64, limit: usize) -> Vec<f64> {
    let mut print_z = first;
    let mut out = vec![first];
    while out.len() < limit && print_z + 0.5 * height < top {
        print_z += height;
        out.push(print_z);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_needs_its_middle_inside_the_object() {
        let count = |top| layer_tops(0.2, 0.2, top, 1000).len();
        assert_eq!([0.05, 0.2, 0.29, 0.31].map(count), [1, 1, 1, 2]);
        // The middle of the third layer is at the top exactly, that of the 23rd just above it
        // because the sum of the heights is.
        assert_eq!(count(0.5), 2);
        assert_eq!(count(4.5), 22);
        assert_eq!(layer_tops(0.2, 0.2, 100., 3), [0.2, 0.4, 0.6000000000000001]);
        assert_eq!(layer_tops(0.3, 0.1, 0.5, 9), [0.3, 0.4, 0.5]);
    }
}

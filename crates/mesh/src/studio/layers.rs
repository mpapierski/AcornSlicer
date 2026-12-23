// SPDX-License-Identifier: AGPL-3.0-only
//! The layers of an object: Bambu Studio v02.09.02.62, `layer_height_profile_from_ranges()` and
//! `generate_object_layers()` (src/libslic3r/Slicing.cpp; Prusa Research, Bambu Lab and
//! contributors) for an object with one layer height above the first layer.

const EPSILON: f64 = 1e-4;

/// `SlicingParameters` in millimetres.
#[derive(Clone, Copy, Debug)]
pub struct LayerHeights {
    pub first: f64,
    pub height: f64,
    /// `min_layer_height`, never more than `height`.
    pub least: f64,
    /// `object_print_z_height()`
    pub object: f64,
}

impl LayerHeights {
    /// The `print_z` of every layer, at most `limit` of them. Its middle is below the top of
    /// the object, except for that of the first one.
    #[must_use]
    pub fn tops(&self, limit: usize) -> Vec<f64> {
        let profile = self.profile();
        let mut print_z = self.first;
        let mut slice_z = 0.5_f64.mul_add(self.least, print_z);
        let mut out = vec![print_z];
        let mut at = 0;
        while out.len() < limit && slice_z < self.object {
            while profile.get(at + 1).is_some_and(|next| slice_z >= next[0]) {
                at += 1;
            }
            let [z, mut height] = profile[at];
            if let Some(next) = profile.get(at + 1) {
                // Between two equal heights this can still differ from them in the last bit.
                let t = (slice_z - z) / (next[0] - z);
                height = (1. - t).mul_add(height, t * next[1]);
            }
            if 0.5_f64.mul_add(height, print_z) >= self.object {
                break;
            }
            print_z += height;
            slice_z = 0.5_f64.mul_add(self.least, print_z);
            out.push(print_z);
        }
        out
    }

    /// Heights of layers by the height where they apply.
    fn profile(&self) -> Vec<[f64; 2]> {
        let near = |a: f64, b: f64| (a - b).abs() < EPSILON;
        let mut out: Vec<[f64; 2]> = vec![];
        let mut append = |z: f64, height: f64| {
            if let Some(&[last_z, last]) = out.last()
                && near(last, height)
            {
                if near(last_z, z) {
                    return;
                }
                if out.len() >= 2 && near(out[out.len() - 2][1], height) {
                    out.last_mut().unwrap()[0] = z;
                    return;
                }
            }
            out.push([z, height]);
        };
        append(0., self.first);
        append(self.first, self.first);
        if self.first < self.object {
            append(self.first, self.height);
            append(self.object, self.height);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tops(first: f64, height: f64, object: f64) -> Vec<f64> {
        LayerHeights { first, height, least: height.min(0.08), object }.tops(1000)
    }

    #[test]
    fn a_layer_needs_its_middle_inside_the_object() {
        let count = |object| tops(0.2, 0.2, object).len();
        assert_eq!([0.05, 0.2, 0.29, 0.31].map(count), [1, 1, 1, 2]);
        // The middle of the third layer is at the top exactly, that of the 23rd just above it
        // because the sum of the heights is.
        assert_eq!(count(0.5), 2);
        assert_eq!(count(4.5), 22);
        let all = LayerHeights { first: 0.2, height: 0.2, least: 0.08, object: 100. };
        assert_eq!(all.tops(3), [0.2, 0.4, 0.6000000000000001]);
        assert_eq!(LayerHeights { object: f64::NAN, ..all }.tops(3), [0.2]);
        assert_eq!(LayerHeights { object: f64::INFINITY, ..all }.tops(3).len(), 3);
    }

    /// The numbers are those that Studio dumped for boxes of these heights.
    #[test]
    fn heights_have_the_last_bits_of_studios_profile() {
        let tops = |[first, height, least, object]: [f64; 4]| {
            LayerHeights { first, height, least, object }.tops(1000)
        };
        assert_eq!(tops([0.2, 0.2, 0.08, 0.8999999761581421]), [0.2, 0.4, 0.6, 0.8]);
        let thin = tops([0.22, 0.22, 0.08, 0.9733232259750366]);
        assert_eq!(thin, [0.22, 0.44000000000000006, 0.66, 0.88]);
        let high = tops([0.3, 0.24, 0.16, 5.196889400482178]);
        assert_eq!(high.len(), 21);
        assert_eq!(high[8..12], [2.2199999999999998, 2.46, 2.6999999999999997, 2.9399999999999995]);
        // The smallest height of the nozzle decides on some of them.
        assert_ne!(tops([0.3, 0.24, 0.07, 5.196889400482178]), high);
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, Arachne/BeadingStrategy.
//! Equal outer/inner pitches, no outer inset and one central distribution
//! band, as used by FillConcentricInternal and FillFloatingConcentric.
use crate::bead::Line;

#[derive(Clone, Copy)]
pub(super) struct Strategy {
    pitch: f64,
    min_bead: f64,
    pub min_feature: f64,
    pub nozzle: f64,
    split: f64,
    add: f64,
}

/// A position on one side of the skeleton, measured from the boundary.
/// Width here is a spacing. The rounded cross section is added once when
/// converting junctions to physical extrusion widths.
#[derive(Clone, Copy, Debug)]
pub(super) struct Bead {
    pub offset: f64,
    pub width: f64,
}

impl Strategy {
    pub fn new(line: Line, nozzle_um: u32) -> Self {
        let nozzle = f64::from(nozzle_um);
        let min_bead = 0.85 * nozzle;
        let ratio = min_bead / line.width_um as f64;
        Self {
            pitch: line.pitch_um as f64,
            min_bead,
            min_feature: 0.25 * nozzle,
            nozzle,
            split: (2. * ratio - 1.).clamp(0.01, 0.99),
            add: ratio.clamp(0.01, 0.99),
        }
    }

    pub fn count(self, thickness: f64) -> usize {
        if thickness < self.min_feature {
            return 0;
        }
        if thickness <= 2. * self.pitch {
            return 1 + usize::from(thickness > self.threshold(1));
        }
        let base = (thickness / self.pitch).floor() as usize;
        base + usize::from(thickness >= self.threshold(base))
    }

    pub fn threshold(self, count: usize) -> f64 {
        if count == 0 {
            self.min_feature
        } else {
            let ratio = if count % 2 == 1 { self.split } else { self.add };
            (count as f64 + ratio) * self.pitch
        }
    }

    /// Distance before and after the threshold along a central edge.
    pub fn transition(self, count: usize) -> [f64; 2] {
        let ratio = if count % 2 == 1 { self.split } else { self.add };
        let length = if count == 0 { 10. } else { self.nozzle };
        [length * (1. - ratio), length * ratio]
    }

    pub fn layout(self, thickness: f64, count: usize) -> Vec<Bead> {
        // WideningBeadingStrategy::compute checks the input thickness
        // even when a filtered transition has assigned a positive count.
        if count == 0 || thickness < self.min_feature {
            return vec![];
        }
        if count == 1 {
            let width = if thickness < self.pitch {
                thickness.max(self.min_bead)
            } else {
                thickness
            };
            return vec![Bead {
                offset: thickness * 0.5,
                width,
            }];
        }
        // RedistributeBeadingStrategy leaves the outer pair nominal for
        // counts above two. DistributedBeadingStrategy with radius one
        // assigns the entire error to the centre bead or pair.
        let pairs = count / 2;
        let mut half = Vec::with_capacity(count.div_ceil(2));
        for inset in 0..count.div_ceil(2) {
            let start = inset as f64 * self.pitch;
            let width = if inset * 2 + 2 < count {
                self.pitch
            } else if inset == pairs {
                thickness - 2. * start
            } else {
                thickness * 0.5 - start
            };
            half.push(Bead {
                offset: start + 0.5 * width,
                width,
            });
        }
        half
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_and_add_use_extrusion_width_and_pitch_separately() {
        let s = Strategy::new(
            Line {
                width_um: 420,
                pitch_um: 377,
            },
            400,
        );
        for (t, n) in [
            (99, 0),
            (100, 1),
            (610, 1),
            (611, 2),
            (1059, 2),
            (1060, 3),
            (1364, 3),
            (1365, 4),
        ] {
            assert_eq!(s.count(f64::from(t)), n, "thickness {t}");
        }
        let minimum = s.layout(150., 1);
        assert_eq!((minimum[0].offset, minimum[0].width), (75., 340.));
        for t in (400..6000).step_by(13) {
            let thickness = f64::from(t);
            let count = s.count(thickness);
            let beads = s.layout(thickness, count);
            let mut covered = 0.;
            for (i, b) in beads.iter().enumerate() {
                assert_eq!(b.offset, covered + b.width / 2.);
                if i * 2 + 2 < count {
                    assert_eq!(b.width, 377.);
                }
                covered += if 2 * i + 1 == count {
                    b.width / 2.
                } else {
                    b.width
                };
            }
            assert_eq!(covered, thickness / 2.);
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Nominal geometry of supported, non-bridging FDM lines. Coordinates and
//! offsets snap to micrometres, volume keeps the unrounded cross section.
use crate::{Point, Regions, geometry, stages::Normalize};
use pipeline::{Result, Stage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BeadShape {
    #[default]
    Rectangular,
    /// Straight sides between two semicircular ends of diameter layer height.
    Rounded,
}

impl BeadShape {
    pub(crate) fn spacing_um(self, width_um: i64, height_um: u32) -> f64 {
        match self {
            Self::Rectangular => width_um as f64,
            Self::Rounded => width_um as f64 - f64::from(height_um) * (1. - std::f64::consts::FRAC_PI_4),
        }
    }

    /// The extrusion multiplier is a material property, outside this calculation.
    pub fn area_mm2(self, width_um: i64, height_um: u32) -> Result<f64> {
        if width_um <= 0 || height_um == 0 {
            return Err("Extruding moves require positive width and height".into());
        }
        if self == Self::Rounded && width_um < i64::from(height_um) {
            return Err("Rounded line width must be at least the layer height".into());
        }
        Ok(self.spacing_um(width_um, height_um) * f64::from(height_um) / 1e6)
    }

    pub(crate) fn line(self, width_um: u32, height_um: u32) -> Line {
        let width_um = i64::from(width_um);
        let pitch_um = if self == Self::Rounded && width_um < i64::from(height_um) {
            0
        } else {
            self.spacing_um(width_um, height_um).round() as i64
        };
        Line { width_um, pitch_um }
    }
}

/// Projection for integer geometry. Different heights that round to the same
/// spacing can reuse paths while their actual extrusion still changes.
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub(crate) struct Line {
    pub width_um: i64,
    pub pitch_um: i64,
}

impl Line {
    /// Flow.cpp 142–148. Studio stores the original supported line as
    /// floats in mm before fitting or truncating to its polygon grid.
    pub(crate) fn rounded_spacing_mm(self, height_um: u32) -> f32 {
        let width = self.width_um as f32 / 1000.;
        let height = height_um as f32 / 1000.;
        width - height * (1. - std::f64::consts::FRAC_PI_4) as f32
    }

    /// Bambu Studio v02.09.02.62, Fill::_adjust_solid_spacing and
    /// Flow::with_spacing. Preserve the difference between bead width and
    /// pitch and carry fractional micrometres through the fitted grid.
    pub(crate) fn fit(self, span: i64) -> (Line, i64) {
        self.fit_working(span * crate::geometry::FinePolygons::UNITS_PER_UM)
    }
    pub(crate) fn fit_working(self, span: i64) -> (Line, i64) {
        // Fit on the integer clipping grid before converting to the
        // nanometre pitch used by the row generator.
        const SCALE: i64 = crate::geometry::FinePolygons::UNITS_PER_UM;
        let nominal = self.pitch_um * SCALE;
        let width = span - 1;
        let intervals = width / nominal;
        let step = if intervals > 0 {
            (width / intervals).min(nominal * 6 / 5)
        } else {
            nominal
        };
        let step_nm = step * (1000 / SCALE);
        let pitch_um = (step_nm + 500) / 1000;
        (
            Line {
                width_um: self.width_um + pitch_um - self.pitch_um,
                pitch_um,
            },
            step_nm,
        )
    }

    pub fn validate(self) -> Result<()> {
        if self.width_um <= 0 {
            return Err("Line width must be positive".into());
        }
        if self.pitch_um <= 0 {
            return Err("Rounded line width must be at least the layer height".into());
        }
        Ok(())
    }
}

impl std::fmt::Display for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:.3} mm wide · {:.3} mm spacing",
            self.width_um as f64 / 1000.,
            self.pitch_um as f64 / 1000.
        )
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub p: Point,
    pub spacing: f64,
}

// Adapted from Bambu Studio v02.09.02.62 (Bambu Lab and contributors),
// VariableWidth::thick_polyline_to_extrusion_paths_2 and
// FillFloatingConcentric::floating_thick_polyline_to_extrusion_paths.
// Subdivide steep tapers and use the length-weighted mean spacing on
// each width run. Motion planning can reverse the resulting widths with
// their edges without changing deposited volume.
pub(crate) fn variable(chain: &[Sample], extra: i64) -> Option<(crate::Ring, Vec<i64>)> {
    let mut points = vec![chain.first()?.p];
    let mut widths_um = vec![];
    width_runs(chain, WidthGrid::Object, |run, spacing| {
        points.extend_from_slice(&run[1..]);
        widths_um.resize(points.len() - 1, spacing.round().max(1.) as i64 + extra);
    });
    (!widths_um.is_empty()).then_some((points, widths_um))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WidthGrid {
    Object,
    Working,
}

// VariableWidth.cpp:101–213. Each overflowing width range starts a new
// path. Both vertices and the mean spacing stay in the input grid until
// the caller projects the bead width and endpoints.
pub(crate) fn width_runs(chain: &[Sample], grid: WidthGrid, mut emit: impl FnMut(&[Point], f64)) {
    let Some(&first) = chain.first() else { return };
    let units = match grid {
        WidthGrid::Object => 1.,
        WidthGrid::Working => geometry::FinePolygons::UNITS_PER_UM as f64,
    };
    let tolerance = 50. * units;
    let xy = |p: Point| p.map(|x| x as f64);
    let mut run = vec![first.p];
    let mut sum = 0.;
    let mut total = 0.;
    let mut range = [first.spacing; 2];
    let outside =
        |width: f64, [lo, hi]: [f64; 2]| (width - lo).abs().max((width - hi).abs()) > tolerance;
    let mut finish = |points: &mut Vec<Point>, sum: &mut f64, total: &mut f64| {
        if *total > 0.1 * units {
            emit(points, *sum / *total);
        }
        let last = *points.last().unwrap();
        points.clear();
        points.push(last);
        *sum = 0.;
        *total = 0.;
    };
    let norm = |[x, y]: [f64; 2]| match grid {
        WidthGrid::Object => x.hypot(y),
        // Eigen's norm determines whether the interpolated width is
        // just over the tolerance at a multiple of the split interval.
        WidthGrid::Working => (x * x + y * y).sqrt(),
    };
    let mut edges = chain.array_windows().copied();
    let mut pending = Vec::new();
    while let Some([a, b]) = pending.pop().or_else(|| edges.next()) {
        let delta = geometry::sub(xy(b.p), xy(a.p));
        let length = norm(delta);
        if length == 0. {
            continue;
        }
        // Short edges still contribute to the weighted mean, but do
        // not trigger a restart of their own.
        let split = length >= 0.1 * units && outside(b.spacing, range);
        let n = if split {
            ((b.spacing - a.spacing).abs() / tolerance).ceil().max(1.) as usize
        } else {
            1
        };
        if n > 1 {
            finish(&mut run, &mut sum, &mut total);
            range = [a.spacing; 2];
            if grid == WidthGrid::Working {
                // VariableWidth.cpp:172–181 reinserts all new edges and
                // tests them again in seed order. A nominally equal split
                // may itself overflow the width range after interpolation.
                let unit = delta.map(|v| v / length);
                let mut end = b;
                for step in (1..n).rev() {
                    let distance = step as f64 * (length / n as f64);
                    let mid = Sample {
                        p: geometry::along(xy(a.p), unit, distance).map(|x| x as i64),
                        spacing: a.spacing + distance * (b.spacing - a.spacing) / length,
                    };
                    pending.push([mid, end]);
                    end = mid;
                }
                pending.push([a, end]);
                continue;
            }
        }
        let mut prev = a;
        for step in 1..=n {
            let Sample { p, spacing } = if step == n {
                b
            } else {
                let t = step as f64 / n as f64;
                Sample {
                    p: geometry::along(xy(a.p), delta, t).map(|x| x.round() as i64),
                    spacing: a.spacing + t * (b.spacing - a.spacing),
                }
            };
            if p == prev.p {
                continue;
            }
            let d = norm(geometry::sub(xy(p), xy(prev.p)));
            if d >= 0.1 * units {
                if outside(spacing, range) {
                    // An unsplit restart initially tracks the near width only.
                    finish(&mut run, &mut sum, &mut total);
                    range = [prev.spacing; 2];
                } else {
                    range[0] = range[0].min(prev.spacing).min(spacing);
                    range[1] = range[1].max(prev.spacing).max(spacing);
                }
            }
            sum += d * (prev.spacing + spacing) / 2.;
            total += d;
            run.push(p);
            prev = Sample { p, spacing };
        }
    }
    finish(&mut run, &mut sum, &mut total);
}

#[test]
fn recheck_taper_pieces_at_the_width_threshold() {
    // From a T-slot arm in 10 nm units. The fifth of six nominally
    // equal pieces spans 5000.000000000004 units of width. Studio
    // splits it again and truncates its new vertex toward zero.
    let samples = [
        Sample {
            p: [0, 5000],
            spacing: 50_000.,
        },
        Sample {
            p: [16_667, 30_000],
            spacing: 20_000.,
        },
    ];
    let mut ends = Vec::new();
    width_runs(&samples, WidthGrid::Working, |run, _| {
        ends.push(*run.last().unwrap());
    });
    assert_eq!(
        ends,
        [
            [2777, 9166],
            [5555, 13333],
            [8333, 17500],
            [11111, 21666],
            [12500, 23749],
            [13889, 25833],
            [16667, 30000],
        ]
    );
}

#[test]
fn an_unsplit_restart_uses_the_near_width_for_the_next_comparison() {
    // At 380 the first range (300 to 340) is exceeded, but the
    // individual edge from 340 to 380 does not need subdivision.
    // The following 315 is compared with 340. Only then are 380
    // and 315 both included, forcing the final 300 into a new run.
    let samples = [300., 340., 380., 315., 300.]
        .into_iter()
        .enumerate()
        .map(|(i, spacing)| Sample {
            p: [i as i64 * 1000, 0],
            spacing,
        })
        .collect::<Vec<_>>();
    let (points, widths) = variable(&samples, 43).unwrap();
    assert_eq!(points, samples.iter().map(|s| s.p).collect::<Vec<_>>());
    assert_eq!(widths, [363, 397, 397, 351]);
}

/// Expand the post-wall interior before partitioning it into fill roles.
/// Percentage refers to the mean of the last wall and solid line spacings.
#[derive(Hash)]
pub(crate) struct Overlap {
    pub percent: u8,
    pub wall_pitch_um: i64,
    pub solid_pitch_um: i64,
}
impl Overlap {
    pub(crate) fn extension(&self) -> i64 {
        ((self.wall_pitch_um + self.solid_pitch_um) * i64::from(self.percent) + 100) / 200
    }
}
impl Stage for Overlap {
    type Input = Regions;
    type Output = Regions;
    const NAME: &'static str = "Infill overlap";
    fn settings(&self) -> String {
        format!(
            "{}% · extend fill by {:.3} mm",
            self.percent,
            self.extension() as f64 / 1000.
        )
    }
    fn run(&self, interior: &Regions) -> Result<Regions> {
        let distance = self.extension();
        if distance == 0 || interior.is_empty() {
            return Ok(interior.clone());
        }
        if distance > (self.wall_pitch_um + 1) / 2 {
            return Err("Infill overlap exceeds the innermost wall centre".into());
        }
        geometry::expand(interior, distance)
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

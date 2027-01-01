// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, LayerRegion::bridging_flow(frPerimeter)
//! and Flow::with_cross_section. Select the bead after clipping the seam.
//! Neither changing a feed nor changing the order changes this projection.
use crate::{MoveKind, Segment, Wall, WallBand, bead::BeadShape, bridge::ExternalFlow};
use pipeline::{Result, Stage};

/// Sorted, directed pieces of the deposited wall with bridge cross sections.
/// Empty layers have the same identity for every choice of bridge flow.
#[derive(Default, Hash)]
pub struct WallBeads {
    pub segments: Vec<Segment>,
    pub width_um: i64,
    nominal_um: u32,
}

impl WallBeads {
    /// `segments` are sorted.
    pub(crate) fn new(segments: Vec<Segment>, width_um: i64) -> Self {
        Self { segments, width_um, nominal_um: width_um.try_into().unwrap_or_default() }
    }

    pub(crate) fn strand(&self, wall: &Wall, segment: Segment) -> (MoveKind, i64) {
        let depth = wall.depth;
        if self.segments.binary_search(&segment).is_ok() {
            (
                MoveKind::OverhangWall {
                    depth,
                    nominal_um: self.nominal_um,
                },
                self.width_um,
            )
        } else {
            (MoveKind::Wall { depth }, wall.width_um)
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<WallBeads>() + self.segments.capacity() * size_of::<Segment>()
    }
}

#[derive(Hash)]
pub(crate) enum WallStrand {
    Thin {
        inner_um: u32,
        height_um: u32,
        shape: BeadShape,
        ratio: u32,
    },
    Round(i64),
}

impl WallStrand {
    pub(crate) fn new(p: crate::Planning, height_um: u32) -> Self {
        match p.bridges.external_flow() {
            ExternalFlow::Round => Self::Round(p.bridges.round_line().width_um),
            ExternalFlow::Thin(ratio) => Self::Thin {
                inner_um: p.widths.inner_um,
                height_um,
                shape: BeadShape::Rounded,
                ratio,
            },
        }
    }
}

impl Stage for WallStrand {
    type Input = Vec<(Segment, WallBand)>;
    type Output = WallBeads;
    const NAME: &'static str = "Overhang beads";
    fn settings(&self) -> String {
        match *self {
            Self::Round(d) => format!("Round · {d} µm diameter"),
            Self::Thin {
                inner_um,
                height_um,
                ratio,
                shape,
            } => format!(
                "{shape:?} · {inner_um} × {height_um} µm · {:.1}% flow",
                f64::from(ratio) / 10.
            ),
        }
    }
    fn run(&self, bands: &Self::Input) -> Result<WallBeads> {
        let segments: Vec<_> = bands
            .iter()
            .filter_map(|&(segment, band)| {
                matches!(band, WallBand::Span | WallBand::Unsupported).then_some(segment)
            })
            .collect();
        if segments.is_empty() {
            return Ok(WallBeads::default());
        }
        let (width_um, nominal_um) = match *self {
            Self::Round(d) => (
                d,
                u32::try_from(d).map_err(|_| "Invalid round wall diameter")?,
            ),
            Self::Thin {
                inner_um,
                height_um,
                shape,
                ratio,
            } => {
                let w = i64::from(inner_um);
                shape.area_mm2(w, height_um)?;
                let spacing = shape.spacing_um(w, height_um);
                let scale = f64::from(ratio) / 1000.;
                // Reducing flow keeps the height. Increasing it keeps the
                // centre spacing and increases the height of the shoulders.
                let extra = if ratio <= 1000 {
                    spacing
                } else {
                    w as f64 - spacing
                };
                let width = (w as f64 + extra * (scale - 1.)).round() as i64;
                shape.area_mm2(width, height_um)?;
                (width, inner_um)
            }
        };
        if width_um <= 0 {
            return Err("Overhang wall needs a positive bead width".into());
        }
        Ok(WallBeads {
            segments,
            width_um,
            nominal_um,
        })
    }
    fn bytes(out: &WallBeads) -> usize {
        out.bytes()
    }
}

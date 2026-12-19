//! Partition solid fill according to the support actually present one layer
//! below. Carry only the remaining sparse area to the next layer so it
//! cannot lay a second thick strand over an existing bridge.
mod anchoring;
use crate::{
    FillAreas, InfillPaths, Point, Regions,
    bead::Line,
    geometry,
    stages::{Normalize, Rectilinear},
};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BridgeSettings {
    pub enabled: bool,
    /// Diameter of the selected tool, independent of solid line width.
    pub nozzle_um: u32,
    pub flow_permille: u32,
    /// Zero selects automatic direction, 180 selects the X axis.
    pub angle_degrees: u16,
    /// Internal strands are always round. Open-air strands can be thin.
    pub thick_external: bool,
}

impl Default for BridgeSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            nozzle_um: 400,
            flow_permille: 1000,
            angle_degrees: 0,
            thick_external: false,
        }
    }
}

impl BridgeSettings {
    pub(crate) fn round_line(self) -> Line {
        let diameter =
            (f64::from(self.nozzle_um) * (f64::from(self.flow_permille) / 1000.).sqrt()).round() as i64;
        Line {
            width_um: diameter,
            pitch_um: diameter + 50,
        }
    }
    pub(crate) fn external_flow(self) -> ExternalFlow {
        if self.enabled && self.thick_external {
            ExternalFlow::Round
        } else {
            ExternalFlow::Thin(if self.enabled { self.flow_permille } else { 1000 })
        }
    }
}

#[derive(Clone, Copy, Debug, Hash)]
pub(crate) enum ExternalFlow {
    Thin(u32),
    Round,
}

#[derive(Hash)]
pub struct BridgeAreas {
    pub top: Artifact<Regions>,
    pub bottom: Artifact<Regions>,
    pub sparse: Artifact<Regions>,
    pub internal: Artifact<Regions>,
    pub external: Artifact<Regions>,
    /// Solid or perimeter material in the preceding layer.
    pub landings: Artifact<Regions>,
}

#[derive(Clone, Hash)]
pub struct BridgePaths {
    pub lines: Artifact<InfillPaths>,
    pub angle_degrees: u16,
    /// Geometric estimate only. Sparse strands are deliberately excluded
    /// from the landing mask. The export checks must distinguish the two roles.
    pub without_two_landings: usize,
    pub adjusted_ends: usize,
    pub omitted_extensions: usize,
}

pub struct BridgeBranch {
    pub areas: LayerPort<BridgeAreas>,
    pub internal_area: LayerPort<Regions>,
    pub external_area: LayerPort<Regions>,
    pub proposed: LayerPort<BridgePaths>,
    pub internal: LayerPort<BridgePaths>,
    pub external: LayerPort<BridgePaths>,
}

type Layer = (Artifact<FillAreas>, Artifact<Window<Regions>>);

#[derive(Hash)]
struct Detect {
    over_sparse: bool,
    solid_pitch_um: i64,
    landing_um: i64,
}

impl Stage for Detect {
    type Input = (Artifact<Layer>, Artifact<Regions>);
    type Output = BridgeAreas;
    const NAME: &'static str = "Bridge areas";

    fn settings(&self) -> String {
        format!(
            "Previous layer · {} · {:.3} mm landing",
            if self.over_sparse {
                "air and sparse fill"
            } else {
                "air only"
            },
            self.landing_um as f64 / 1000.
        )
    }

    fn run(&self, (layer, sparse): &Self::Input) -> Result<BridgeAreas> {
        let (fill, below) = &**layer;
        let empty = Artifact::new(vec![]);
        let mut out = BridgeAreas {
            top: fill.top.clone(),
            bottom: fill.bottom.clone(),
            sparse: fill.sparse.clone(),
            internal: empty.clone(),
            external: empty.clone(),
            landings: empty,
        };
        let Some(prev) = below.at(-1) else { return Ok(out) }; // Bed contact
        if fill.top.is_empty() && fill.bottom.is_empty() {
            return Ok(out);
        }
        let mut solid = (*fill.top).clone();
        solid.extend(fill.bottom.iter().cloned());
        let solid = geometry::normalize(&solid)?;
        let air = geometry::difference(&solid, prev)?;
        // An edge strip next to a perimeter is supported over a short
        // distance. Only seed round strands in genuinely exposed areas.
        let margin = 3 * self.solid_pitch_um;
        let internal = if self.over_sparse && !sparse.is_empty() {
            let open = geometry::Insets::new(sparse).at(margin)?;
            let over_sparse = geometry::intersection(&solid, &open)?;
            if over_sparse.is_empty() {
                vec![]
            } else {
                geometry::Insets::new(&over_sparse).at(self.solid_pitch_um)?
            }
        } else {
            vec![]
        };
        if air.is_empty() && internal.is_empty() {
            return Ok(out);
        }
        let mut interior = solid;
        interior.extend(fill.sparse.iter().cloned());
        let interior = geometry::normalize(&interior)?;
        let air = if air.is_empty() {
            air
        } else {
            geometry::intersection(&interior, &geometry::expand(&air, 2 * self.solid_pitch_um)?)?
        };
        // Restore the inset. Allow a bounded extension toward neighbouring
        // sparse strands, clipped to the original post-wall interior. The
        // same extended mask is subtracted from all three ordinary fills.
        let internal = if internal.is_empty() {
            internal
        } else {
            let grown = geometry::expand(&internal, margin + self.solid_pitch_um + self.landing_um)?;
            // Thick strands sag into the preceding layer. Keep them
            // inside its actual sparse region, including when a sloped
            // roof produced a neighbouring bridge on the previous layer.
            let over_sparse = geometry::intersection(&grown, sparse)?;
            geometry::difference(&geometry::intersection(&over_sparse, &interior)?, &air)?
        };
        let residual = |area: &Regions| -> Result<_> {
            Ok(Artifact::new(geometry::difference(
                &geometry::difference(area, &air)?,
                &internal,
            )?))
        };
        out.sparse = residual(&fill.sparse)?;
        out.top = residual(&fill.top)?;
        out.bottom = residual(&fill.bottom)?;
        out.external = Artifact::new(air);
        out.internal = Artifact::new(internal);
        out.landings = if self.over_sparse && !sparse.is_empty() {
            Artifact::new(geometry::difference(prev, sparse)?)
        } else {
            prev.clone()
        };
        Ok(out)
    }

    fn bytes(o: &BridgeAreas) -> usize {
        size_of::<BridgeAreas>()
            + [
                &o.top,
                &o.bottom,
                &o.sparse,
                &o.internal,
                &o.external,
                &o.landings,
            ]
            .into_iter()
            .map(|r| Normalize::bytes(r))
            .sum::<usize>()
    }
}

// Use even-odd crossings on canonical rings, including their boundaries.
fn supported([x, y]: Point, regions: &Regions) -> bool {
    let mut inside = false;
    for ring in regions {
        for (&[ax, ay], &[bx, by]) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            if y < ay.min(by) || y > ay.max(by) {
                continue;
            }
            let cross = i128::from(bx - ax) * i128::from(y - ay) - i128::from(by - ay) * i128::from(x - ax);
            if cross == 0 && (ax.min(bx)..=ax.max(bx)).contains(&x) {
                return true;
            }
            if (ay > y) != (by > y) && (cross > 0) == (by > ay) {
                inside = !inside;
            }
        }
    }
    inside
}

#[derive(Hash)]
struct SpanLines {
    line: Line,
    internal: bool,
    angle: u16,
}

impl Stage for SpanLines {
    type Input = (Artifact<Regions>, Artifact<Regions>);
    type Output = BridgePaths;
    const NAME: &'static str = "Bridge lines";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "{} · {} · {}",
            if self.internal { "Internal" } else { "Over air" },
            self.line,
            if self.angle == 0 {
                "auto".into()
            } else {
                format!("{}°", self.angle)
            }
        )
    }

    fn run(&self, (area, landings): &Self::Input) -> Result<BridgePaths> {
        if self.angle > 180 {
            return Err("Bridge angle exceeds 180 degrees".into());
        }
        let line = self.line;
        let mut output = BridgePaths {
            lines: Artifact::new(InfillPaths {
                width_um: line.width_um,
                segments: vec![],
            }),
            angle_degrees: 0,
            adjusted_ends: 0,
            omitted_extensions: 0,
            without_two_landings: 0,
        };
        if area.is_empty() {
            return Ok(output);
        }
        line.validate()?;
        // Cross the alternating sparse lines at an oblique angle. In open
        // air prefer two solid endpoints, then the shorter free span.
        let angles: &[u16] = if self.angle != 0 {
            std::slice::from_ref(&self.angle)
        } else if self.internal {
            &[45, 135]
        } else {
            &[0, 90, 45, 135]
        };
        // Over air the centre of a bridge can finish just past the
        // solid mask even though its end cap still overlaps a bank.
        // Prefer fully seated lines, then consider projected bead contact.
        // A separate audit checks the actual deposited strands.
        let reach = if self.internal || self.angle != 0 || landings.is_empty() {
            vec![]
        } else {
            geometry::expand(landings, (line.width_um / 2 - 1).max(0))?
        };
        let mut best = (true, u64::MAX, u64::MAX, u64::MAX);
        for &angle in angles {
            let segments = geometry::angled_lines(area, angle, line)?;
            if segments.is_empty() {
                continue;
            }
            let mut lost = 0.;
            let mut free = 0.;
            let mut total = 0.;
            let mut longest = 0_f64;
            let mut unanchored = 0;
            for &[a, b] in &segments {
                let length = ((a[0] - b[0]) as f64).hypot((a[1] - b[1]) as f64);
                total += length;
                longest = longest.max(length);
                if !supported(a, landings) || !supported(b, landings) {
                    unanchored += 1;
                    lost += length;
                    if !supported(a, &reach) || !supported(b, &reach) {
                        free += length;
                    }
                }
            }
            let score = (
                unanchored != 0,
                (free / total * 1e6).round() as u64,
                (lost / total * 1e6).round() as u64,
                longest.round() as u64,
            );
            if score < best {
                best = score;
                output = BridgePaths {
                    lines: Artifact::new(InfillPaths {
                        width_um: line.width_um,
                        segments,
                    }),
                    angle_degrees: angle % 180,
                    adjusted_ends: 0,
                    omitted_extensions: 0,
                    without_two_landings: unanchored,
                };
            }
        }
        Ok(output)
    }
    fn bytes(p: &BridgePaths) -> usize {
        size_of::<BridgePaths>() + Rectilinear::bytes(&p.lines)
    }
}

impl BridgeBranch {
    pub(crate) fn detect(
        solid: Line,
        sparse_line: Line,
        regions: &LayerPort<Regions>,
        split: &LayerPort<FillAreas>,
        density: u8,
    ) -> LayerPort<BridgeAreas> {
        let below = regions.window(-1..=-1, Boundary::Empty).expect("previous layer");
        // A 45° span travels sqrt(2) times the perpendicular pitch to
        // cross the next sparse line. Bound growth at twelve solid pitches.
        let landing_um = if (1..100).contains(&density) {
            (sparse_line.pitch_um * 142 / i64::from(density)).min(12 * solid.pitch_um)
        } else {
            0
        };
        split.zip(&below).scan(
            Artifact::new(vec![]),
            Detect {
                over_sparse: density < 100,
                solid_pitch_um: solid.pitch_um,
                landing_um,
            },
            |area| &area.sparse,
        )
    }

    pub(crate) fn new(
        settings: BridgeSettings,
        solid: Line,
        areas: LayerPort<BridgeAreas>,
        walls: &LayerPort<crate::WallPaths>,
        infill: &LayerPort<crate::ConnectedInfill>,
        optional: &LayerPort<Regions>,
    ) -> Self {
        let internal_area = areas.select("Internal span", |a| &a.internal);
        let external_area = areas.select("Air span", |a| &a.external);
        let support = areas.select("Bridge landings", |a| &a.landings);
        let spans = |area: &LayerPort<Regions>, internal| {
            let line = if internal || settings.thick_external {
                settings.round_line()
            } else {
                solid
            };
            area.zip(&support).map(SpanLines {
                line,
                internal,
                angle: settings.angle_degrees,
            })
        };
        let proposed = spans(&internal_area, true);
        let internal = anchoring::plan(&proposed, walls, infill, &support, optional);
        let external = spans(&external_area, false);
        Self {
            areas,
            internal_area,
            external_area,
            proposed,
            internal,
            external,
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PrintObject::discover_vertical_shells
//! (Bambu Lab, Prusa Research and contributors). Single-material layer windows.
use crate::{FillAreas, Regions, Strength, geometry, stages::Normalize};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage, Window, WindowSpec};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VerticalShell {
    #[default]
    Disabled,
    Partial,
    Enabled,
}
impl VerticalShell {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Partial => "partial",
            Self::Enabled => "enabled",
        }
    }
}

pub struct ShellBranch {
    pub mode: VerticalShell,
    pub wall_window: WindowSpec,
    pub face_window: WindowSpec,
    pub mask: LayerPort<Regions>,
    pub areas: LayerPort<FillAreas>,
}

impl ShellBranch {
    pub(crate) fn build(
        interior: &LayerPort<Regions>,
        regions: &LayerPort<Regions>,
        fill: &LayerPort<FillAreas>,
        strength: Strength,
        planning: &crate::Planning,
        heights: crate::Heights,
    ) -> Self {
        let mode = planning.vertical_shell;
        let depth = |layers: u8, thickness: u32, outer_height: u32| {
            if layers == 0 {
                return 0;
            }
            let extra = thickness
                .saturating_sub(outer_height)
                .div_ceil(heights.normal_um);
            extra.max(u32::from(layers - 1)).min(i32::MAX as u32 - 1) as i32
        };
        let below = depth(
            strength.bottom_layers,
            planning.bottom_shell_thickness_um,
            heights.normal_um,
        );
        let first_below = depth(
            strength.bottom_layers,
            planning.bottom_shell_thickness_um,
            heights.first_um,
        );
        let bottom_window = below.max(first_below);
        let above = depth(
            strength.top_layers,
            planning.top_shell_thickness_um,
            heights.normal_um,
        );
        // Only full mode needs neighbouring wall offsets. Both modes
        // project the actual exposed faces, including the outermost layer.
        let wall_window = if mode == VerticalShell::Enabled && strength.walls > 0 {
            WindowSpec::new(-bottom_window..=above, Boundary::Empty)
        } else {
            WindowSpec::new(0..=0, Boundary::Empty)
        }
        .expect("current layer included");
        let face_window = WindowSpec::new(-bottom_window - 1..=above + 1, Boundary::Empty).unwrap();
        let adjacent = interior
            .window(wall_window.offsets(), Boundary::Empty)
            .unwrap();
        let slices = regions
            .window(face_window.offsets(), Boundary::Empty)
            .unwrap();
        let sparse = fill.select("Sparse candidate", |f| &f.sparse);
        let anchors = [
            strength.top_layers == 1 && above == 0,
            strength.bottom_layers == 1 && below.min(first_below) == 0,
        ];
        let project = |width, outer, height| Project {
            mode,
            below,
            first_below,
            above,
            anchors,
            anchor_pitch: if anchors.contains(&true) {
                planning.bead_shape.line(outer, height).pitch_um
            } else {
                0
            },
            has_walls: strength.walls > 0,
            pitch_um: planning.bead_shape.line(width, height).pitch_um,
        };
        let w = planning.widths;
        let mask = adjacent.zip(&slices).zip(&sparse).map_first(
            project(
                w.first_um.unwrap_or(w.solid_um),
                w.first_um.unwrap_or(w.outer_um),
                heights.first_um,
            ),
            project(w.solid_um, w.outer_um, heights.normal_um),
        );
        let areas = fill.zip(&mask).map(Reinforce);
        Self {
            mode,
            wall_window,
            face_window,
            mask,
            areas,
        }
    }
}

#[derive(Hash)]
struct Project {
    mode: VerticalShell,
    below: i32,
    first_below: i32,
    has_walls: bool,
    anchors: [bool; 2],
    anchor_pitch: i64,
    above: i32,
    pitch_um: i64,
}
type Neighbours = (Artifact<Window<Regions>>, Artifact<Window<Regions>>);
impl Stage for Project {
    type Input = (Artifact<Neighbours>, Artifact<Regions>);
    type Output = Regions;
    const NAME: &'static str = "Vertical shell";
    fn settings(&self) -> String {
        format!(
            "{:?} · {} above · {} below · {:.3} mm pitch",
            self.mode,
            self.above,
            self.below,
            self.pitch_um as f64 / 1000.
        )
    }
    fn run(&self, (neighbours, sparse): &Self::Input) -> Result<Regions> {
        let (stack, slices) = &**neighbours;
        let here = stack.at(0).expect("current layer");
        if sparse.is_empty() || here.is_empty() {
            return Ok(vec![]);
        }
        if self.pitch_um <= 0 {
            return Err("Expected positive solid line pitch".into());
        }
        let mut shell = vec![];
        let mut common: Option<Regions> = None;
        let mut last = here.fingerprint();
        for (dir, depth, anchor) in [
            (1, self.above, self.anchors[0]),
            (-1, self.below.max(self.first_below), self.anchors[1]),
        ] {
            // With a single skin there may be no projected layer. Anchor
            // the exposed edge one outside-wall spacing into the next slice.
            if anchor && let Some(adjacent) = slices.at(dir) {
                let projected = if dir > 0 {
                    self.above
                } else if slices.at(-2).is_none() {
                    self.first_below
                } else {
                    self.below
                };
                if projected == 0 {
                    let face = geometry::difference(slices.at(0).unwrap(), adjacent)?;
                    if !face.is_empty() {
                        let grown =
                            geometry::expand(&face, self.pitch_um / 20 + self.anchor_pitch)?;
                        shell.extend(geometry::intersection(&grown, adjacent)?);
                    }
                }
            }
            for n in 1..=depth {
                let Some(layer) = slices.at(dir * n) else {
                    break;
                };
                let next = slices.at(dir * (n + 1));
                // Only a projection to the plate includes the first
                // layer's height in the distance between layer bottoms.
                if dir < 0
                    && n > if next.is_none() {
                        self.first_below
                    } else {
                        self.below
                    }
                {
                    continue;
                }
                if let Some(other) = stack.at(dir * n)
                    && other.fingerprint() != here.fingerprint()
                    && other.fingerprint() != last
                {
                    last = other.fingerprint();
                    common = Some(geometry::intersection(
                        common.as_deref().unwrap_or(here),
                        other,
                    )?);
                }
                let face = match next {
                    Some(other) if other.fingerprint() == layer.fingerprint() => continue,
                    Some(other) => geometry::difference(layer, other)?,
                    None => (**layer).clone(),
                };
                if !face.is_empty() {
                    shell.extend(geometry::expand(&face, self.pitch_um / 20)?);
                }
            }
        }
        if let Some(common) = common {
            shell.extend(geometry::difference(here, &common)?);
        }
        if shell.is_empty() {
            return Ok(vec![]);
        }
        // Keep the already-solid part of the projected faces as the
        // seed for opening. Clipping to sparse here would discard the
        // narrow overlap along every existing solid boundary in Partial.
        let seed_area = if self.has_walls { here } else { sparse };
        let extra = geometry::intersection(seed_area, &geometry::normalize(&shell)?)?;
        if extra.is_empty() {
            return Ok(vec![]);
        }
        let spacing = (self.pitch_um * 105 + 50) / 100;
        let open = spacing * 325 / 1000;
        let close = spacing * 6 / 10;
        let seed = geometry::Insets::new(&extra).at(open)?;
        if seed.is_empty() {
            return Ok(vec![]);
        }
        let grown = geometry::expand(&seed, open + close)?;
        let solid = geometry::Insets::new(&grown).at(close - spacing / 5)?;
        let mut kept = vec![];
        for component in geometry::components(&solid) {
            let area2 = component
                .iter()
                .map(|r| geometry::twice_area(r))
                .sum::<i128>();
            let small = |length: i64| area2 < i128::from(spacing) * length as i128 * 2;
            if small(8000) {
                let hidden = match (slices.at(-1), slices.at(1)) {
                    (Some(lower), Some(upper)) => {
                        geometry::difference(&component, lower)?.is_empty()
                            && geometry::difference(&component, upper)?.is_empty()
                    }
                    _ => false,
                };
                if (small(1500) || hidden)
                    && geometry::difference(sparse, &geometry::expand(&component, spacing)?)?.len()
                        >= sparse.len()
                {
                    continue;
                }
            }
            kept.extend(component);
        }
        geometry::intersection(sparse, &kept)
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

#[derive(Hash)]
struct Reinforce;
impl Stage for Reinforce {
    type Input = (Artifact<FillAreas>, Artifact<Regions>);
    type Output = FillAreas;
    const NAME: &'static str = "Reinforce fill";
    fn settings(&self) -> String {
        "Move wall projections from sparse to solid before bridge detection".into()
    }
    fn run(&self, (fill, mask): &Self::Input) -> Result<FillAreas> {
        if mask.is_empty() {
            return Ok(FillAreas {
                internal: None,
                top: fill.top.clone(),
                bottom: fill.bottom.clone(),
                sparse: fill.sparse.clone(),
            });
        }
        let mut solid = (*fill.top).clone();
        solid.extend(mask.iter().cloned());
        Ok(FillAreas {
            internal: None,
            top: Artifact::new(geometry::normalize(&solid)?),
            bottom: fill.bottom.clone(),
            sparse: Artifact::new(geometry::difference(&fill.sparse, mask)?),
        })
    }
    fn bytes(out: &FillAreas) -> usize {
        size_of::<FillAreas>() + Normalize::bytes(&out.top) + Normalize::bytes(&out.sparse)
    }
}

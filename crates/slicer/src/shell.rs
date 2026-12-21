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

/// Both sides of the same cut. The mask is the material added to the
/// existing shell, never the projected stencil outside the sparse region.
#[derive(Hash)]
pub struct ShellPartition {
    /// Whether this layer projected the unrounded Classic fill boundaries.
    pub fine_walls: bool,
    pub(crate) sparse_cut: Option<Artifact<ShellCut>>,
    pub added: Artifact<Regions>,
    pub sparse: Artifact<Regions>,
}
/// Retain the inputs to both boolean operations. The two results have
/// different roles when the solid fill group precedes sparse infill.
#[derive(Hash)]
pub(crate) struct ShellCut {
    pub domain: Artifact<geometry::FineRegions>,
    pub stencil: geometry::FineRegions,
}

impl ShellPartition {
    fn unchanged(sparse: &Artifact<Regions>) -> Self {
        Self {
            fine_walls: false,
            sparse_cut: None,
            added: Artifact::default(),
            sparse: sparse.clone(),
        }
    }

    fn split(sparse: &Artifact<Regions>, shell: &Regions) -> Result<Self> {
        // PrintObject::discover_vertical_shells clips both sides with the
        // regularized shell. Reusing the intersection as the cutter can
        // connect separate islands by a rounding sliver on an oblique edge.
        let added = geometry::intersection(sparse, shell)?;
        if added.is_empty() {
            return Ok(Self::unchanged(sparse));
        }
        Ok(Self {
            fine_walls: false,
            sparse_cut: None,
            added: Artifact::new(added),
            sparse: Artifact::new(geometry::difference(sparse, shell)?),
        })
    }
}

pub struct ShellBranch {
    pub mode: VerticalShell,
    pub wall_window: WindowSpec,
    pub face_window: WindowSpec,
    pub partition: LayerPort<ShellPartition>,
    pub mask: LayerPort<Regions>,
    pub areas: LayerPort<FillAreas>,
}

impl ShellBranch {
    pub(crate) fn build(
        interior: &LayerPort<Regions>,
        detail: Option<&LayerPort<geometry::FineRegions>>,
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
        let sparse = fill.derive("Reinforcement candidates", |f| {
            (f.sparse.clone(), f.internal.clone())
        });
        let masks = adjacent.zip(&slices).zip(&sparse);
        let inputs = if let Some(detail) = detail {
            let fine = detail
                .window(wall_window.offsets(), Boundary::Empty)
                .unwrap();
            masks
                .zip(&fine)
                .derive("Wall projection inputs", |(masks, fine)| {
                    let (neighbours, candidates) = &**masks;
                    // Only layers with sparse material can add a shell.
                    let uses_walls = !candidates.0.is_empty();
                    ProjectInput {
                        neighbours: neighbours.clone(),
                        candidates: candidates.clone(),
                        walls: uses_walls.then(|| fine.clone()),
                    }
                })
        } else {
            masks.derive("Surface projection inputs", |(neighbours, candidates)| {
                ProjectInput {
                    neighbours: neighbours.clone(),
                    candidates: candidates.clone(),
                    walls: None,
                }
            })
        };
        let anchors = [
            strength.top_layers == 1 && above == 0,
            strength.bottom_layers == 1 && below.min(first_below) == 0,
        ];
        let project = |width, outer, height| Project {
            mode,
            opening_um: if planning.surfaces.is_some() {
                i64::from(planning.widths.outer_um) / 10
            } else {
                0
            },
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
            correction: if planning.surfaces.is_some() {
                crate::classic::PitchCorrection::new(planning.bead_shape, height)
            } else {
                Default::default()
            },
        };
        let w = planning.widths;
        let partition = inputs.map_first(
            project(
                w.first_um.unwrap_or(w.solid_um),
                w.first_um.unwrap_or(w.outer_um),
                heights.first_um,
            ),
            project(w.solid_um, w.outer_um, heights.normal_um),
        );
        let mask = partition.select("Added shell", |p| &p.added);
        let remainder = partition.select("Sparse after shell", |p| &p.sparse);
        let areas = fill.zip(&mask.zip(&remainder)).map(Reinforce);
        Self {
            mode,
            wall_window,
            face_window,
            partition,
            mask,
            areas,
        }
    }
}

#[derive(Hash)]
struct Project {
    opening_um: i64,
    mode: VerticalShell,
    below: i32,
    first_below: i32,
    has_walls: bool,
    anchors: [bool; 2],
    anchor_pitch: i64,
    above: i32,
    pitch_um: i64,
    correction: crate::classic::PitchCorrection,
}
type Neighbours = (Artifact<Window<Regions>>, Artifact<Window<Regions>>);
#[derive(Hash)]
struct ProjectInput {
    neighbours: Artifact<Neighbours>,
    candidates: Artifact<(Artifact<Regions>, Option<Artifact<Regions>>)>,
    walls: Option<Artifact<Window<geometry::FineRegions>>>,
}

/// PrintObject::discover_vertical_shells. Intersect the actual
/// neighbouring fill boundaries on the same grid as the Classic walls.
fn common_walls<'a>(
    here: &Artifact<geometry::FineRegions>,
    others: impl Iterator<Item = &'a Artifact<geometry::FineRegions>>,
) -> Result<geometry::FinePolygons> {
    let mut common = here.polygons();
    let mut last = here.fingerprint();
    for other in others {
        if other.fingerprint() != here.fingerprint() && other.fingerprint() != last {
            last = other.fingerprint();
            common = common.intersection(&other.polygons())?;
            if common.is_empty() {
                break;
            }
        }
    }
    Ok(common)
}

fn projected_walls(stack: &Window<Regions>, offsets: &[i32]) -> Result<Regions> {
    let here = stack.at(0).expect("current layer");
    let mut common: Option<Regions> = None;
    let mut last = here.fingerprint();
    for &offset in offsets {
        let other = stack.at(offset).expect("projected layer");
        if other.fingerprint() != here.fingerprint() && other.fingerprint() != last {
            last = other.fingerprint();
            common = Some(geometry::intersection(
                common.as_deref().unwrap_or(here),
                other,
            )?);
        }
    }
    match common {
        Some(common) => geometry::difference(here, &common),
        None => Ok(vec![]),
    }
}

impl Stage for Project {
    type Input = ProjectInput;
    type Output = ShellPartition;
    const NAME: &'static str = "Vertical shell";
    const VERSION: u32 = 7;
    fn settings(&self) -> String {
        format!(
            "{:?} · {} above · {} below · {:.3} mm pitch",
            self.mode,
            self.above,
            self.below,
            self.pitch_um as f64 / 1000.
        )
    }
    fn run(&self, input: &Self::Input) -> Result<Self::Output> {
        let (sparse, existing) = &*input.candidates;
        let (stack, slices) = &*input.neighbours;
        let here = stack.at(0).expect("current layer");
        if sparse.is_empty() || here.is_empty() {
            return Ok(ShellPartition::unchanged(sparse));
        }
        if self.pitch_um <= 0 {
            return Err("Expected positive solid line pitch".into());
        }
        let face = |layer: &Regions, neighbour: &Regions| -> Result<_> {
            let area = geometry::difference(layer, neighbour)?;
            if self.opening_um == 0 {
                return Ok(area);
            }
            let core = geometry::Insets::new(&area).at(self.opening_um)?;
            geometry::Insets::new(&core).at(-self.opening_um)
        };
        let mut shell = vec![];
        let mut projected = Vec::new();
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
                    let face = face(slices.at(0).unwrap(), adjacent)?;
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
                if stack.at(dir * n).is_some() {
                    projected.push(dir * n);
                }
                let face = match next {
                    Some(other) if other.fingerprint() == layer.fingerprint() => continue,
                    Some(other) => face(layer, other)?,
                    None => (**layer).clone(),
                };
                if !face.is_empty() {
                    let expanded = if self.opening_um > 0 {
                        geometry::Insets::new(&face).at_um(-(self.pitch_um as f64) * 0.05)?
                    } else {
                        geometry::expand(&face, self.pitch_um / 20)?
                    };
                    shell.extend(expanded);
                }
            }
        }
        if shell.is_empty() && projected.is_empty() {
            return Ok(ShellPartition::unchanged(sparse));
        }
        // Keep the already-solid part of the projected faces as the
        // seed for opening. Clipping to sparse here would discard the
        // narrow overlap along every existing solid boundary in Partial.
        let mut internal = (**sparse).clone();
        if let Some(existing) = existing {
            internal.extend(existing.iter().cloned());
            internal = geometry::normalize(&internal)?;
        }
        let seed_area = if existing.is_some() || !self.has_walls {
            &internal
        } else {
            &**here
        };
        let spacing = (self.pitch_um * 105 + 50) / 100;
        let pitch = self.correction.spacing(self.pitch_um) * 1.05;
        let mut stencil = None;
        let solid = if let Some(walls) = &input.walls {
            let current = walls.at(0).expect("current layer");
            let others = projected
                .iter()
                .map(|&offset| walls.at(offset).expect("same wall window"));
            let common = common_walls(current, others)?;
            // The classifier has cut skins on the object grid. Transfer
            // just those cuts to the fine interior. Intersecting with the
            // entire rounded interior would also move untouched wall edges.
            let skins = geometry::difference(here, &internal)?;
            let domain = current
                .polygons()
                .difference(&geometry::FinePolygons::new(&skins))?;
            let mut projected = domain.difference(&common)?;
            if !shell.is_empty() {
                let faces = geometry::FinePolygons::new(&geometry::normalize(&shell)?);
                projected = projected.union(&faces.intersection(&domain.safety()?)?)?;
            }
            if projected.is_empty() {
                // A flat prism still used the fine wall window to decide
                // that no further shell material was needed.
                return Ok(ShellPartition {
                    fine_walls: true,
                    ..ShellPartition::unchanged(sparse)
                });
            }
            if let Some(existing) = existing
                && !existing.is_empty()
            {
                projected = projected.union(&geometry::FinePolygons::new(existing))?;
            }
            let shell = projected.shell(pitch)?;
            let solid = shell.projected_regions()?;
            stencil = Some((current, shell.grid()));
            solid
        } else {
            shell.extend(projected_walls(stack, &projected)?);
            let mut extra = geometry::intersection(seed_area, &geometry::normalize(&shell)?)?;
            if extra.is_empty() {
                return Ok(ShellPartition::unchanged(sparse));
            }
            if let Some(existing) = existing
                && !existing.is_empty()
            {
                extra.extend(existing.iter().cloned());
                extra = geometry::normalize(&extra)?;
            }
            if existing.is_some() {
                geometry::FinePolygons::new(&extra)
                    .shell(pitch)?
                    .into_regions()?
            } else {
                let open = spacing * 325 / 1000;
                let close = spacing * 6 / 10;
                let seed = geometry::Insets::new(&extra).at(open)?;
                if seed.is_empty() {
                    return Ok(ShellPartition::unchanged(sparse));
                }
                let grown = geometry::expand(&seed, open + close)?;
                geometry::Insets::new(&grown).at(close - spacing / 5)?
            }
        };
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
                    && geometry::difference(&internal, &geometry::expand(&component, spacing)?)?
                        .len()
                        >= internal.len()
                {
                    continue;
                }
            }
            kept.extend(component);
        }
        let mut partition = ShellPartition::split(sparse, &kept)?;
        partition.fine_walls = input.walls.is_some();
        if let Some((current, stencil)) = stencil
            && !partition.added.is_empty()
            && !partition.sparse.is_empty()
        {
            // Both filters operate on complete components. Replaying a cut
            // on a partly skinned island could restore discarded material.
            let domain = if sparse.fingerprint() == here.fingerprint() {
                Some(current.clone())
            } else {
                current.whole_components(sparse)?.map(Artifact::new)
            };
            if let Some(domain) = domain
                && let Some(stencil) = stencil.whole_components(&kept)?
            {
                partition.sparse_cut = Some(Artifact::new(ShellCut { domain, stencil }));
            }
        }
        Ok(partition)
    }
    fn bytes(out: &ShellPartition) -> usize {
        Normalize::bytes(&out.added)
            + Normalize::bytes(&out.sparse)
            + out
                .sparse_cut
                .as_deref()
                .map_or(0, |cut| cut.domain.bytes() + cut.stencil.bytes())
    }
}

#[derive(Hash)]
struct Reinforce;
impl Stage for Reinforce {
    type Input = (
        Artifact<FillAreas>,
        Artifact<(Artifact<Regions>, Artifact<Regions>)>,
    );
    type Output = FillAreas;
    const NAME: &'static str = "Reinforce fill";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        "Move wall projections from sparse to solid before bridge detection".into()
    }
    fn run(&self, (fill, partition): &Self::Input) -> Result<FillAreas> {
        let (mask, sparse) = &**partition;
        if mask.is_empty() {
            return Ok(FillAreas {
                internal: fill.internal.clone(),
                top: fill.top.clone(),
                bottom: fill.bottom.clone(),
                sparse: fill.sparse.clone(),
            });
        }
        let mut solid = (**fill.internal.as_ref().unwrap_or(&fill.top)).clone();
        solid.extend(mask.iter().cloned());
        let solid = Artifact::new(geometry::normalize(&solid)?);
        Ok(FillAreas {
            internal: fill.internal.as_ref().map(|_| solid.clone()),
            top: if fill.internal.is_some() {
                fill.top.clone()
            } else {
                solid
            },
            bottom: fill.bottom.clone(),
            sparse: sparse.clone(),
        })
    }
    fn bytes(out: &FillAreas) -> usize {
        crate::skin::SplitFill::bytes(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{geometry::area_mm2, skin::Faces};

    #[test]
    fn wall_opening_distinguishes_boundaries_with_identical_micrometre_outlines() {
        let here = Artifact::new(geometry::FineRegions::from_regions(&[vec![
            [0, 0],
            [10000, 0],
            [10000, 16000],
            [0, 16000],
        ]]));
        let other = |delta| {
            let material = vec![vec![
                [259, -100],
                [10100, -100],
                [10100, 16100],
                [259, 16100],
            ]];
            Artifact::new(
                geometry::FinePolygons::new(&material)
                    .grow(delta)
                    .unwrap()
                    .grid(),
            )
        };
        // At this pitch the opening removes 257.35 µm. A second
        // short-edge filter drops the remaining 1.25 µm edge in the
        // narrower projection but retains the 2.05 µm edge in the wider.
        let small = other(0.4);
        let large = other(-0.4);
        assert_eq!(
            small.polygons().into_regions().unwrap(),
            large.polygons().into_regions().unwrap()
        );
        let project = |layer| {
            let common = common_walls(&here, std::iter::once(layer)).unwrap();
            here.polygons()
                .difference(&common)
                .unwrap()
                .shell(377.07 * 1.05)
                .unwrap()
                .into_regions()
                .unwrap()
        };
        assert!(project(&small).is_empty());
        assert_eq!(project(&large).len(), 1);
        assert!(project(&here).is_empty());
    }

    #[test]
    fn shell_opening_uses_the_fractional_solid_pitch() {
        // At this pitch the opening is 257.35 µm wide. Two integer-grid
        // insets of 128 µm would retain a false sliver in the first strip.
        // The second leaves enough material to survive short-edge filtering.
        let bars = vec![
            vec![[0, 0], [257, 0], [257, 5000], [0, 5000]],
            vec![[2000, 0], [2260, 0], [2260, 5000], [2000, 5000]],
        ];
        let solid = geometry::FinePolygons::new(&bars)
            .shell(377.07 * 1.05)
            .unwrap()
            .into_regions()
            .unwrap();
        assert_eq!(solid.len(), 1);
        assert!(solid[0].iter().all(|p| p[0] > 1000));
    }

    #[test]
    fn projected_mask_cannot_fill_a_hole_or_extend_beyond_the_sparse_input() {
        let sparse = Artifact::new(vec![
            vec![[0, 0], [6000, 0], [6000, 6000], [0, 6000]],
            vec![[2000, 2000], [2000, 4000], [4000, 4000], [4000, 2000]],
        ]);
        let stripe = vec![vec![
            [1000, -1000],
            [5000, -1000],
            [5000, 7000],
            [1000, 7000],
        ]];
        let split = ShellPartition::split(&sparse, &stripe).unwrap();
        assert_eq!(area_mm2(&split.added), 20.);
        assert_eq!(area_mm2(&split.sparse), 12.);
        assert_eq!(geometry::components(&split.sparse).len(), 2);
        assert!(
            geometry::intersection(&split.added, &split.sparse)
                .unwrap()
                .is_empty()
        );
        assert!(
            geometry::difference(&split.added, &sparse)
                .unwrap()
                .is_empty()
        );
        let again = ShellPartition::split(&split.sparse, &stripe).unwrap();
        assert!(again.added.is_empty());
        assert_eq!(again.sparse.fingerprint(), split.sparse.fingerprint());
    }

    #[test]
    fn oblique_cut_exposes_a_separate_pocket_to_the_minimum_area_pass() {
        let interior = Artifact::new(vec![vec![[0, 0], [30000, 3000], [30000, 10000], [0, 7000]]]);
        let stencil = vec![vec![
            [1007, -1000],
            [3007, -1000],
            [3007, 12000],
            [1007, 12000],
        ]];
        let split = ShellPartition::split(&interior, &stencil).unwrap();
        assert_eq!(geometry::components(&split.sparse).len(), 2);
        assert_eq!(area_mm2(&split.added), 14.);

        let fill = Artifact::new(FillAreas {
            sparse: interior.clone(),
            internal: Some(Artifact::default()),
            top: Artifact::default(),
            bottom: Artifact::default(),
        });
        let reinforced = Reinforce
            .run(&(fill, Artifact::new((split.added, split.sparse))))
            .unwrap();
        let faces = Faces {
            minimum_sparse_area_milli_mm2: 15_000,
            shell_um: 0,
            wall_pitch_um: 0,
            solid_pitch_um: 400,
        }
        .run(&(Artifact::new(reinforced), interior))
        .unwrap();
        // Only the pocket to the left of the cut is below 15 mm².
        assert_eq!(geometry::components(&faces.sparse).len(), 1);
        assert!((area_mm2(&faces.sparse) - 188.951).abs() < 0.01);
        assert!((area_mm2(faces.internal.as_ref().unwrap()) - 21.049).abs() < 0.01);
    }
}

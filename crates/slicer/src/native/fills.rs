// SPDX-License-Identifier: AGPL-3.0-only
use super::walls::{FitArcs, Inside};
use super::{
    Collections, Line, Place, SurfaceBranch, Surfaces, WallBranch, Widths, expolygons_bytes, mm,
};
use crate::{Heights, OptionKey, Planning, Strength};
use pipeline::{Artifact, Boundary, LayerPort, Node, Result, Stage, Window};
use std::sync::Arc;
use studio::extrusion::Entity;
use studio::fill::group::{Choice, Flows, groups};
use studio::fill::{self, Below, Group, Pattern};
use studio::{Flow, infill_bridges};

/// The patterns of an object and its sparse infill.
#[derive(Clone, Copy, Hash)]
pub(super) struct Fillers {
    density: u8,
    normal_um: u32,
    top_lines: bool,
    monotonic_bottom: bool,
    monotonic_sub_top: bool,
    narrow: bool,
}

/// Lines along the axes of an object that is centred on its origin.
pub(super) fn fill_settings() -> fill::Settings {
    fill::Settings { angle: 0., origin: clipper6::Point::default() }
}

impl Fillers {
    pub fn new(planning: &Planning, strength: Strength, heights: Heights) -> Self {
        let surfaces = planning.surfaces.expect("supported settings have typed surfaces");
        Self {
            density: strength.density.percent(),
            normal_um: heights.normal_um,
            top_lines: surfaces.monotonic_lines,
            monotonic_bottom: surfaces.monotonic_bottom,
            monotonic_sub_top: surfaces.monotonic_sub_top,
            narrow: planning.detect_narrow_internal_solid_infill,
        }
    }

    pub fn choice(&self) -> Choice {
        let or_lines = |wanted, pattern| if wanted { pattern } else { Pattern::Rectilinear };
        Choice {
            sparse: Pattern::Rectilinear,
            density: self.density.into(),
            solid: Pattern::Rectilinear,
            sub_top: or_lines(self.monotonic_sub_top, Pattern::Monotonic),
            top: or_lines(self.top_lines, Pattern::MonotonicLine),
            bottom: or_lines(self.monotonic_bottom, Pattern::Monotonic),
            narrow: self.narrow,
        }
    }

    pub fn flows(&self, w: &Widths, line: &Line) -> Flows {
        let usual = Flow::new(mm(w.sparse), mm(self.normal_um), mm(w.nozzle));
        Flows {
            sparse: w.flow(w.sparse, line),
            solid: w.flow(w.solid, line),
            top: w.flow(w.solid, line),
            sparse_spacing: usual.spacing,
        }
    }

    pub fn describe(&self) -> String {
        let Choice { solid, sub_top, top, bottom, .. } = self.choice();
        format!(
            "{}% rectilinear · solid {solid:?} · below top {sub_top:?} · top {top:?} · bottom {bottom:?}",
            self.density
        )
    }
}

/// Areas of a layer by how they are filled.
#[derive(Hash)]
pub(crate) struct Groups(Vec<Group>);

/// `group_fills()`
#[derive(Hash)]
struct GroupFills {
    widths: Widths,
    fillers: Fillers,
}

impl Stage for GroupFills {
    type Input = (Artifact<(Artifact<Window<Surfaces>>, Artifact<Inside>)>, Artifact<Line>);
    type Output = Groups;
    const NAME: &'static str = "Fill groups";
    fn settings(&self) -> String {
        self.fillers.describe()
    }
    fn run(&self, (input, line): &Self::Input) -> Result<Groups> {
        let (near, inside) = &**input;
        let surfaces = |offset| near.at(offset).map(|s| s.0.as_slice());
        let own = surfaces(0).ok_or("Missing fill surfaces")?;
        let flows = self.fillers.flows(&self.widths, line);
        let choice = self.fillers.choice();
        Ok(Groups(groups(own, surfaces(-1), &inside.within, &flows, &choice)))
    }
    fn bytes(out: &Groups) -> usize {
        let one = |g: &Group| {
            size_of::<Group>() + expolygons_bytes(&g.areas) + expolygons_bytes(&g.within_walls)
        };
        out.0.iter().map(one).sum()
    }
}

/// `Layer::make_fills()`
#[derive(Hash)]
struct Fill {
    widths: Widths,
    fillers: Fillers,
}

type Lower = (Artifact<Surfaces>, Artifact<Place>);

impl Stage for Fill {
    /// Areas, the paths between walls and the two layers below.
    type Input = (Artifact<(Artifact<Groups>, Artifact<Collections>)>, Artifact<Window<Lower>>);
    type Output = Collections;
    const NAME: &'static str = "Fills";
    fn settings(&self) -> String {
        self.fillers.describe()
    }
    fn run(&self, (input, near): &Self::Input) -> Result<Collections> {
        let (groups, gaps) = &**input;
        let layer = near.at(0).ok_or("Missing fill layer")?.1.index;
        let floats = |g: &Group| g.pattern == Pattern::FloatingConcentric;
        let below = match near.at(-1) {
            Some(lower) if groups.0.iter().any(floats) => {
                let surfaces = &lower.0.0;
                let flows = self.fillers.flows(&self.widths, &lower.1.line());
                let lines = infill_bridges::sparse_lines(
                    surfaces,
                    near.at(-2).map(|lowest| lowest.0.0.as_slice()),
                    lower.1.index,
                    &flows,
                    &self.fillers.choice(),
                    &fill_settings(),
                );
                Below::new(surfaces, &lines, &flows.sparse)
            }
            _ => Below::default(),
        };
        let fills = groups.0.iter().flat_map(|g| fill::fill(g, layer, &below, &fill_settings()));
        let collection = |entity| match entity {
            Entity::Collection(c) => c,
            _ => unreachable!("a fill is a collection"),
        };
        let mut out: Vec<_> = fills.map(collection).collect();
        out.extend_from_slice(&gaps.0);
        Ok(Collections(out))
    }
    fn bytes(out: &Collections) -> usize {
        out.bytes()
    }
}

pub(crate) struct FillBranch {
    /// Lines of all areas and the gaps between walls, with their arcs.
    pub paths: LayerPort<Collections>,
    pub stages: Vec<Arc<Node>>,
}

impl FillBranch {
    #[expect(clippy::too_many_arguments, reason = "one call, from the object")]
    pub(super) fn build(
        surfaces: &SurfaceBranch,
        walls: &WallBranch,
        places: &LayerPort<Place>,
        widths: Widths,
        planning: &Planning,
        strength: Strength,
        heights: Heights,
        reads: &mut crate::reads::Reads,
    ) -> Self {
        use OptionKey::*;
        let fillers = Fillers::new(planning, strength, heights);
        let lines = places.derive("Line heights", Place::line);
        let near = surfaces.fill.window(-1..=0, Boundary::Empty).expect("fixed window");
        let groups =
            near.zip(&walls.inside).zip(&lines).map(GroupFills { widths, fillers });
        let near = surfaces.fill.zip(places).window(-2..=0, Boundary::Empty).expect("fixed window");
        let fills = groups.zip(&walls.gaps).zip(&near).map(Fill { widths, fillers });
        for node in [&groups.node, &fills.node] {
            reads.lines(node, planning.bead_shape, |first| {
                let mut keys = vec![Infill, MonotonicTop, MonotonicBottom, MonotonicSubTop];
                if first && widths.first.is_some() {
                    keys.push(FirstWidth);
                } else {
                    keys.extend([SolidWidth, SparseWidth]);
                }
                keys
            });
        }
        let paths =
            fills.map(FitArcs { resolution_um: planning.wall_resolution.max_deviation_um });
        reads.bind(&paths.node, [WallResolution]);
        let stages = [&groups.node, &fills.node, &paths.node].map(Arc::clone).into();
        Self { paths, stages }
    }
}

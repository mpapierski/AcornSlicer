// SPDX-License-Identifier: AGPL-3.0-only
use super::walls::{FitArcs, Inside};
use super::{
    Collections, Line, LineRole, Place, SurfaceBranch, Surfaces, WallBranch, Widths, expolygons_bytes, mm,
};
use crate::reads::Reads;
use crate::{BeadShape, Heights, OptionKey, Planning, Strength, TopPattern};
use pipeline::{Artifact, Boundary, LayerPort, Node, Result, Stage, Window};
use std::sync::Arc;
use studio::extrusion::Entity;
use studio::fill::group::{Choice, Flows, groups};
use studio::fill::{self, Below, Group, Pattern};
use studio::surfaces::Kind;
use studio::{Flow, infill_bridges};

/// The patterns of an object and its sparse infill. They are not part of any key: each layer
/// gets its `Filling`.
#[derive(Clone, Copy)]
pub(super) struct Fillers {
    density: u8,
    normal_um: u32,
    top: TopPattern,
    monotonic_bottom: bool,
    monotonic_sub_top: bool,
    pub narrow: bool,
}

/// Sparse infill of a layer.
#[derive(Clone, Copy, Hash)]
struct Sparse {
    /// Percent.
    density: u8,
    flow: Flow,
    /// On a usual layer, so that the lines meet on all layers.
    usual: Flow,
}

/// What the settings mean for the areas that a layer has. It says nothing about others, so
/// another density leaves layers without sparse infill alone.
#[derive(Clone, Copy, Hash)]
pub(super) struct Filling {
    sparse: Option<Sparse>,
    solid: Option<Flow>,
    top: Option<Flow>,
    /// Bridges only tell whether it is monotonic.
    top_pattern: TopPattern,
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
            top: surfaces.top_pattern,
            monotonic_bottom: surfaces.monotonic_bottom,
            monotonic_sub_top: surfaces.monotonic_sub_top,
            narrow: planning.detect_narrow_internal_solid_infill,
        }
    }

    fn filling(&self, surfaces: &Surfaces, line: &Line, w: &Widths) -> Filling {
        let any = |test: fn(Kind) -> bool| surfaces.0.iter().any(|s| test(s.kind));
        let sparse = || Sparse {
            density: self.density,
            flow: w.flow(LineRole::Sparse, line),
            usual: w.flow(LineRole::Sparse, &Line { first: false, height: mm(self.normal_um) }),
        };
        let top = any(|kind| kind == Kind::Top);
        let bridge = any(|kind| matches!(kind, Kind::BottomBridge | Kind::InternalBridge));
        let monotonic = self.top == TopPattern::Monotonic;
        Filling {
            sparse: any(|kind| !kind.is_solid()).then(sparse),
            solid: any(|kind| kind.is_solid() && kind != Kind::Top)
                .then(|| w.flow(LineRole::Solid, line)),
            top: top.then(|| w.flow(LineRole::Top, line)),
            top_pattern: if top || (bridge && monotonic) { self.top } else { TopPattern::default() },
            monotonic_bottom: self.monotonic_bottom
                && any(|kind| matches!(kind, Kind::Bottom | Kind::BottomBridge)),
            monotonic_sub_top: self.monotonic_sub_top && any(|kind| kind == Kind::SubTop),
            narrow: self.narrow
                && any(|kind| matches!(kind, Kind::InternalSolid | Kind::SubTop)),
        }
    }

    /// The filling of each layer with these surfaces.
    pub fn of(
        self,
        surfaces: &LayerPort<Surfaces>,
        lines: &LayerPort<Line>,
        widths: Widths,
    ) -> LayerPort<Filling> {
        let filling = move |(surfaces, line): &(Artifact<Surfaces>, Artifact<Line>)| {
            self.filling(surfaces, line, &widths)
        };
        surfaces.zip(lines).derive_with_settings("Fill settings", self.describe(), filling)
    }

    /// Names what a stage reads of its `Filling`.
    pub fn bind(&self, node: &Node, widths: Widths, shape: BeadShape, reads: &mut Reads) {
        use OptionKey::*;
        reads.lines(node, shape, |first| {
            let mut keys = vec![Infill, MonotonicTop, MonotonicBottom, MonotonicSubTop, SparseWidth];
            keys.extend([LineRole::Solid, LineRole::Top].map(|role| widths.key(role, first)));
            keys.dedup();
            keys
        });
    }

    fn describe(&self) -> String {
        let named = |wanted, name| if wanted { name } else { "rectilinear" };
        format!(
            "{}% rectilinear · below top {} · top {} · bottom {}",
            self.density,
            named(self.monotonic_sub_top, "monotonic"),
            match self.top {
                TopPattern::Rectilinear => "rectilinear",
                TopPattern::Monotonic => "monotonic",
                TopPattern::MonotonicLines => "monotonic lines",
            },
            named(self.monotonic_bottom, "monotonic"),
        )
    }
}

impl Filling {
    /// Studio's names for the lines and patterns; None without anything to fill.
    pub fn lines(&self) -> Option<(Flows, Choice)> {
        // An area that the layer does not have needs lines only to complete the table.
        let any = self.solid.or(self.top).or(self.sparse.map(|sparse| sparse.flow))?;
        let sparse = self.sparse.unwrap_or(Sparse { density: 0, flow: any, usual: any });
        let solid = self.solid.unwrap_or(any);
        let or_lines = |wanted, pattern| if wanted { pattern } else { Pattern::Rectilinear };
        let flows = Flows {
            sparse: sparse.flow,
            solid,
            top: self.top.unwrap_or(any),
            sparse_spacing: sparse.usual.spacing,
        };
        let choice = Choice {
            sparse: Pattern::Rectilinear,
            density: sparse.density.into(),
            solid: Pattern::Rectilinear,
            sub_top: or_lines(self.monotonic_sub_top, Pattern::Monotonic),
            top: match self.top_pattern {
                TopPattern::Rectilinear => Pattern::Rectilinear,
                TopPattern::Monotonic => Pattern::Monotonic,
                TopPattern::MonotonicLines => Pattern::MonotonicLine,
            },
            bottom: or_lines(self.monotonic_bottom, Pattern::Monotonic),
            narrow: self.narrow,
        };
        Some((flows, choice))
    }
}

/// Areas of a layer by how they are filled.
#[derive(Hash)]
pub(crate) struct Groups(Vec<Group>);

/// `group_fills()`
#[derive(Hash)]
struct GroupFills;

impl Stage for GroupFills {
    type Input = (Artifact<(Artifact<Window<Surfaces>>, Artifact<Inside>)>, Artifact<Filling>);
    type Output = Groups;
    const NAME: &'static str = "Fill groups";
    fn settings(&self) -> String {
        "Areas with the same lines".into()
    }
    fn run(&self, (input, filling): &Self::Input) -> Result<Groups> {
        let (near, inside) = &**input;
        let surfaces = |offset| near.at(offset).map(|s| s.0.as_slice());
        let own = surfaces(0).ok_or("Missing fill surfaces")?;
        let Some((flows, choice)) = filling.lines() else { return Ok(Groups(Vec::new())) };
        Ok(Groups(groups(own, surfaces(-1), &inside.within, &flows, &choice)))
    }
    fn bytes(out: &Groups) -> usize {
        let one = |g: &Group| {
            size_of::<Group>() + expolygons_bytes(&g.areas) + expolygons_bytes(&g.within_walls)
        };
        out.0.iter().map(one).sum()
    }
}

impl Groups {
    /// Whether some lines have to hold on to the layer below.
    fn float(&self) -> bool {
        self.0.iter().any(|group| group.pattern == Pattern::FloatingConcentric)
    }
}

/// `Layer::make_fills()`
#[derive(Hash)]
struct Fill;

/// The areas of a layer by how they are filled, and its surfaces.
type Areas = (Artifact<Groups>, Artifact<Surfaces>);
/// Whether the number of a layer is odd, and the layer below if that matters.
type Under = (Artifact<bool>, Artifact<Option<Artifact<Areas>>>);

impl Stage for Fill {
    /// Areas, the paths between walls and what is below.
    type Input = (Artifact<(Artifact<Groups>, Artifact<Collections>)>, Artifact<Under>);
    type Output = Collections;
    const NAME: &'static str = "Fills";
    fn settings(&self) -> String {
        "Lines across every other layer".into()
    }
    fn run(&self, (input, under): &Self::Input) -> Result<Collections> {
        let ((own, gaps), (odd, lower)) = (&**input, &**under);
        // Only the direction of the lines depends on the number of the layer.
        let layer = usize::from(**odd);
        let below = (**lower).as_ref().map_or_else(Below::default, |lower| {
            let (groups, surfaces) = (&lower.0.0, &lower.1.0);
            let lines = infill_bridges::lines_of_groups(groups, layer ^ 1, &fill_settings());
            // Without sparse infill there are no lines, whatever their flow.
            let sparse = groups.iter().find(|group| group.kind == Kind::Internal);
            let sparse = sparse.or(own.0.first());
            sparse.map_or_else(Below::default, |sparse| Below::new(surfaces, &lines, &sparse.flow))
        });
        let fills = own.0.iter().flat_map(|g| fill::fill(g, layer, &below, &fill_settings()));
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
        lines: &LayerPort<Line>,
        widths: Widths,
        planning: &Planning,
        strength: Strength,
        heights: Heights,
        reads: &mut Reads,
    ) -> Self {
        let fillers = Fillers::new(planning, strength, heights);
        let filling = fillers.of(&surfaces.fill, lines, widths);
        let near = surfaces.fill.window(-1..=0, Boundary::Empty).expect("fixed window");
        let groups = near.zip(&walls.inside).zip(&filling).map(GroupFills);
        fillers.bind(&groups.node, widths, planning.bead_shape, reads);
        let areas = groups.zip(&surfaces.fill);
        let near = areas.window(-1..=0, Boundary::Empty).expect("fixed window");
        let lower = near.derive("Layer below floating lines", |near| {
            let floats = near.at(0).is_some_and(|own| own.0.float());
            floats.then(|| near.at(-1).cloned()).flatten()
        });
        let odd = places.derive("Layer parity", |place| place.index % 2 == 1);
        let fills = groups.zip(&walls.gaps).zip(&odd.zip(&lower)).map(Fill);
        let paths =
            fills.map(FitArcs { resolution_um: planning.wall_resolution.max_deviation_um });
        reads.bind(&paths.node, [OptionKey::WallResolution]);
        let stages = [&groups.node, &fills.node, &paths.node].map(Arc::clone).into();
        Self { paths, stages }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
use super::walls::{FitArcs, Inside};
use super::shown::{look_of_kind, name_of_kind};
use super::{
    Collections, Drawing, Facts, Line, LineRole, Look, Place, Show, StageView, SurfaceBranch,
    Surfaces, Told, WallBranch, Widths, expolygons_bytes, mm,
};
use crate::reads::Reads;
use crate::settings::on;
use crate::{
    BeadShape, Density, Heights, OptionKey, Planning, SparsePattern, Strength, Switch, TopPattern,
};
use pipeline::{Artifact, Boundary, LayerPort, Node, Result, Stage};
use studio::extrusion::Entity;
use studio::fill::group::{Choice, Flows, groups};
use studio::fill::{self, Below, Group, Pattern, Phase};
use studio::surfaces::{Kind, Surface};
use studio::{Flow, infill_bridges};

/// The patterns of an object and its sparse infill. They are not part of any key: each layer
/// gets its `Filling`.
#[derive(Clone, Copy)]
pub(super) struct Fillers {
    density: Density,
    pattern: SparsePattern,
    degrees: u16,
    normal_um: u32,
    top: TopPattern,
    monotonic_bottom: bool,
    monotonic_sub_top: bool,
    pub narrow: bool,
    /// Whether it matters what bridges are made of.
    pub bridges: bool,
}

/// Sparse infill of a layer.
#[derive(Clone, Copy, Hash)]
struct Sparse {
    density: Density,
    pattern: SparsePattern,
    flow: Flow,
    /// On a usual layer, so that the lines meet on all layers.
    usual: Flow,
}

impl Sparse {
    fn pattern(&self) -> Pattern {
        match self.pattern {
            SparsePattern::Rectilinear => Pattern::Rectilinear,
            SparsePattern::Grid => Pattern::Grid,
            SparsePattern::Gyroid => Pattern::Gyroid,
        }
    }
}

/// What the settings mean for the areas that a layer has. It says nothing about others, so
/// another density leaves layers without sparse infill alone.
#[derive(Clone, Copy, Hash)]
pub(super) struct Filling {
    sparse: Option<Sparse>,
    solid: Option<Flow>,
    top: Option<Flow>,
    /// Over air. On the first layer bridges are solid infill.
    bridge: Option<Flow>,
    /// Over sparse infill.
    internal_bridge: Option<Flow>,
    /// Bridges only tell whether it is monotonic.
    top_pattern: TopPattern,
    monotonic_bottom: bool,
    monotonic_sub_top: bool,
    narrow: bool,
}

impl Fillers {
    pub fn new(planning: &Planning, strength: Strength, heights: Heights) -> Self {
        let surfaces = planning.surfaces.expect("supported settings have typed surfaces");
        let density = strength.density;
        Self {
            density,
            // Studio has no other pattern without gaps.
            pattern: if density < Density::FULL { strength.sparse_pattern } else { SparsePattern::default() },
            degrees: strength.infill_degrees,
            normal_um: heights.normal_um,
            top: surfaces.top_pattern,
            monotonic_bottom: surfaces.monotonic_bottom,
            monotonic_sub_top: surfaces.monotonic_sub_top,
            narrow: planning.detect_narrow_internal_solid_infill,
            bridges: true,
        }
    }

    fn filling(&self, surfaces: &Surfaces, line: &Line, w: &Widths) -> Filling {
        let any = |test: &dyn Fn(Kind) -> bool| surfaces.0.iter().any(|s| test(s.kind));
        let sparse = || Sparse {
            density: self.density,
            pattern: self.pattern,
            flow: w.flow(LineRole::Sparse, line),
            usual: w.flow(LineRole::Sparse, &Line { first: false, height: mm(self.normal_um) }),
        };
        let top = any(&|kind| kind == Kind::Top);
        let is_bridge = |kind| matches!(kind, Kind::BottomBridge | Kind::InternalBridge);
        let bridge = any(&is_bridge);
        let solid = any(&|kind| kind.is_solid() && kind != Kind::Top && !is_bridge(kind));
        let flying = self.bridges && !line.first;
        let monotonic = self.top == TopPattern::Monotonic;
        Filling {
            // Without infill nothing gets lines there.
            sparse: (self.density > Density::NONE && any(&|kind| !kind.is_solid())).then(sparse),
            solid: (solid || (bridge && line.first)).then(|| w.flow(LineRole::Solid, line)),
            top: top.then(|| w.flow(LineRole::Top, line)),
            bridge: (flying && any(&|kind| kind == Kind::BottomBridge))
                .then(|| w.bridge(LineRole::Solid, line)),
            internal_bridge: (flying && any(&|kind| kind == Kind::InternalBridge)).then(|| w.thick()),
            top_pattern: if top || (bridge && monotonic) { self.top } else { TopPattern::default() },
            monotonic_bottom: self.monotonic_bottom
                && any(&|kind| matches!(kind, Kind::Bottom | Kind::BottomBridge)),
            monotonic_sub_top: self.monotonic_sub_top && any(&|kind| kind == Kind::SubTop),
            narrow: self.narrow
                && any(&|kind| matches!(kind, Kind::InternalSolid | Kind::SubTop)),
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
        surfaces.zip(lines).derive("Fill settings", filling)
    }

    /// The place of a layer in patterns that go through all of them.
    fn phase(&self, place: &Place, patterns: impl Iterator<Item = Pattern>) -> Phase {
        // Objects are centred on the origin of the patterns.
        let mut out = Phase::default();
        for pattern in patterns {
            match pattern {
                Pattern::Concentric | Pattern::FloatingConcentric => continue,
                Pattern::Gyroid => out.print_z = place.print_z,
                _ => out.odd = place.index % 2 == 1,
            }
            out.angle = (std::f64::consts::PI * f64::from(self.degrees) / 180.) as f32;
        }
        out
    }

    /// The place of each layer in the pattern of its sparse infill.
    pub fn sparse_phases(
        self,
        places: &LayerPort<Place>,
        filling: &LayerPort<Filling>,
    ) -> LayerPort<Phase> {
        let phase = move |(place, filling): &(Artifact<Place>, Artifact<Filling>)| {
            let sparse = filling.sparse.map(|sparse| sparse.pattern());
            self.phase(place, sparse.into_iter())
        };
        places.zip(filling).derive("Sparse infill phase", phase)
    }

    /// The place of each layer in all of its patterns.
    fn phases(self, places: &LayerPort<Place>, groups: &LayerPort<Groups>) -> LayerPort<Phase> {
        let phase = move |(place, groups): &(Artifact<Place>, Artifact<Groups>)| {
            // Bridges have directions of their own.
            let groups = groups.0.iter().filter(|group| group.bridge_angle < 0.);
            self.phase(place, groups.map(|group| group.pattern))
        };
        places.zip(groups).derive("Fill phase", phase)
    }

    pub fn turned(&self) -> String {
        format!("Turned by {}°", self.degrees)
    }

    /// Whether there is sparse infill that the pattern matters for.
    fn has_pattern(&self) -> bool {
        self.density > Density::NONE && self.density < Density::FULL
    }

    /// Names what a stage reads of its `Phase`.
    pub fn bind_phase(&self, node: &Node, reads: &mut Reads) {
        reads.also(node, &[OptionKey::InfillDirection]);
        if self.has_pattern() {
            reads.also(node, &[OptionKey::SparsePattern]);
        }
        // Gyroids change with the height.
        if self.pattern == SparsePattern::Gyroid && self.density > Density::NONE {
            reads.also(node, &[OptionKey::FirstLayerHeight, OptionKey::LayerHeight]);
        }
    }

    /// Names what a stage reads of its `Filling`.
    pub fn bind(&self, node: &Node, widths: Widths, shape: BeadShape, reads: &mut Reads) {
        use OptionKey::*;
        reads.lines(node, shape, |first| {
            let mut keys = vec![Infill, MonotonicTop, MonotonicBottom, MonotonicSubTop];
            if self.bridges && !first {
                keys.extend([BridgeFlow, ThickBridges]);
            }
            if self.has_pattern() {
                keys.push(OptionKey::SparsePattern);
            }
            if self.density > Density::NONE {
                keys.push(SparseWidth);
                // The distance of the lines is that of a usual layer.
                if first {
                    keys.push(LayerHeight);
                }
            }
            keys.extend([LineRole::Solid, LineRole::Top].map(|role| widths.key(role, first)));
            keys.dedup();
            keys
        });
    }

    /// The patterns, for the stages that get a `Filling`.
    pub fn describe(&self) -> String {
        let named = |wanted, name| if wanted { name } else { "rectilinear" };
        format!(
            "{}% {} · below top {} · top {} · bottom {}",
            self.density.percent(),
            match self.pattern {
                SparsePattern::Rectilinear => "rectilinear",
                SparsePattern::Grid => "grid",
                SparsePattern::Gyroid => "gyroid",
            },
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
    pub fn lines(&self) -> Result<Option<(Flows, Choice)>> {
        let sparse = self.sparse.map(|sparse| sparse.flow);
        let all = [self.solid, self.top, sparse, self.bridge, self.internal_bridge];
        super::printable(all.into_iter().flatten())?;
        // An area that the layer does not have needs lines only to complete the table.
        let Some(any) = all.into_iter().flatten().next() else { return Ok(None) };
        let pattern = SparsePattern::default();
        let sparse = self.sparse.unwrap_or(Sparse { density: Density::NONE, pattern, flow: any, usual: any });
        let solid = self.solid.unwrap_or(any);
        let or_lines = |wanted, pattern| if wanted { pattern } else { Pattern::Rectilinear };
        let flows = Flows {
            sparse: sparse.flow,
            solid,
            top: self.top.unwrap_or(any),
            bridge: self.bridge.unwrap_or(any),
            internal_bridge: self.internal_bridge.unwrap_or(any),
            sparse_spacing: sparse.usual.spacing,
        };
        let choice = Choice {
            sparse: sparse.pattern(),
            density: sparse.density.percent() as f32,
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
        Ok(Some((flows, choice)))
    }
}

/// Areas of a layer by how they are filled.
#[derive(Hash)]
pub(crate) struct Groups(Vec<Group>);

/// `group_fills()`
#[derive(Hash)]
struct GroupFills(Told);

/// The surfaces of a layer, and of the one below the sparse infill, which narrow areas hold on
/// to. The first layer has none below.
type Near = (Artifact<Surfaces>, Artifact<Option<Surfaces>>);

impl Stage for GroupFills {
    type Input = (Artifact<(Artifact<Near>, Artifact<Inside>)>, Artifact<Filling>);
    type Output = Groups;
    const NAME: &'static str = "Fill groups";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!("Areas with the same lines · {}", self.0.0)
    }
    fn run(&self, (input, filling): &Self::Input) -> Result<Groups> {
        let ((own, below), inside) = (&*input.0, &input.1);
        let below = (**below).as_ref().map(|below| below.0.as_slice());
        let Some((flows, choice)) = filling.lines()? else { return Ok(Groups(Vec::new())) };
        Ok(Groups(groups(&own.0, below, &inside.within, &flows, &choice)))
    }
    fn bytes(out: &Groups) -> usize {
        let one = |g: &Group| {
            size_of::<Group>() + expolygons_bytes(&g.areas) + expolygons_bytes(&g.within_walls)
        };
        out.0.iter().map(one).sum()
    }
}

impl Show for Groups {
    fn facts(&self, out: &mut Facts) {
        for group in &self.0 {
            let areas = group.areas.len();
            let pattern = match group.pattern {
                Pattern::Rectilinear => "rectilinear",
                Pattern::Grid => "grid",
                Pattern::Gyroid => "gyroid",
                Pattern::Monotonic => "monotonic",
                Pattern::MonotonicLine => "monotonic lines",
                Pattern::Concentric => "concentric",
                Pattern::FloatingConcentric => "concentric, floating",
            };
            let width = group.flow.width;
            out.say(name_of_kind(group.kind), format!("{areas} · {pattern} · {width:.2} mm"));
        }
    }
    fn draw(&self, out: &mut Drawing) {
        for group in &self.0 {
            // They are solid infill for all but the pattern.
            let look = match group.pattern {
                Pattern::Concentric => Look::Gap,
                Pattern::FloatingConcentric => Look::Overhang,
                _ => look_of_kind(group.kind),
            };
            out.areas(look, &group.areas);
        }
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
struct Fill(Told);

/// The areas of a layer by how they are filled, its surfaces and the phase of its sparse infill.
type Areas = (Artifact<(Artifact<Groups>, Artifact<Surfaces>)>, Artifact<Phase>);
/// The layer below lines that have to hold on to it, and whether parts of them without support
/// are marked.
type Lower = (Artifact<Areas>, bool);
/// The place of a layer in the patterns, and the layer below if that matters.
type Under = (Artifact<Phase>, Artifact<Option<Lower>>);

impl Stage for Fill {
    /// Areas, the paths between walls and what is below.
    type Input = (Artifact<(Artifact<Groups>, Artifact<Collections>)>, Artifact<Under>);
    type Output = Collections;
    const NAME: &'static str = "Fills";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        format!("Lines of each area · {}", self.0.0)
    }
    fn run(&self, (input, under): &Self::Input) -> Result<Collections> {
        let ((own, gaps), (phase, lower)) = (&**input, &**under);
        let below = (**lower).as_ref().map_or_else(Below::default, |(lower, mark)| {
            let (groups, surfaces) = (&lower.0.0.0, &lower.0.1.0);
            let lines = infill_bridges::lines_of_groups(groups, &lower.1);
            // Without sparse infill there are no lines, whatever their flow.
            let sparse = groups.iter().find(|group| group.kind == Kind::Internal);
            let sparse = sparse.or(own.0.first());
            sparse.map_or_else(Below::default, |sparse| Below::new(surfaces, &lines, &sparse.flow, *mark))
        });
        let collection = |entity| match entity {
            Entity::Collection(c) => c,
            _ => unreachable!("a fill is a collection"),
        };
        let mut out = Vec::new();
        for group in &own.0 {
            let fills = fill::fill(group, &below, phase).map_err(|narrow| narrow.to_string())?;
            out.extend(fills.into_iter().map(collection));
        }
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
    pub stages: Vec<StageView>,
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
        let below = surfaces.fill.window(-1..=-1, Boundary::Empty).expect("fixed window");
        let below = below.zip(&filling).derive("Sparse infill below", |(near, filling)| {
            let sparse = |s: &&Surface| matches!(s.kind, Kind::Internal | Kind::InternalVoid);
            let of = |below: &Artifact<Surfaces>| match filling.narrow {
                true => Surfaces(below.0.iter().filter(sparse).cloned().collect()),
                false => Surfaces(Vec::new()),
            };
            near.at(-1).map(of)
        });
        let near = surfaces.fill.zip(&below);
        let (lines, narrow) = (fillers.describe(), on(fillers.narrow));
        let told = format!("{lines} · narrow fill {narrow} · {}", widths.describe_bridges());
        let groups = near.zip(&walls.inside).zip(&filling).map(GroupFills(Told(told)));
        fillers.bind(&groups.node, widths, planning.bead_shape, reads);
        reads.switches(&groups.node, &[Switch::NarrowFill]);
        let sparse_phases = fillers.sparse_phases(places, &filling);
        let areas = groups.zip(&surfaces.fill).zip(&sparse_phases);
        let near = areas.window(-1..=0, Boundary::Empty).expect("fixed window");
        let mark = planning.detect_floating_vertical_shell;
        let lower = near.derive("Layer below floating lines", move |near| {
            let floats = near.at(0).is_some_and(|own| own.0.0.float());
            floats.then(|| near.at(-1).map(|lower| (lower.clone(), mark))).flatten()
        });
        let phases = fillers.phases(places, &groups);
        let told = format!("{} · marks lines without support {}", fillers.turned(), on(mark));
        let fills = groups.zip(&walls.gaps).zip(&phases.zip(&lower)).map(Fill(Told(told)));
        reads.switches(&fills.node, &[Switch::FloatingShells]);
        fillers.bind_phase(&fills.node, reads);
        let paths = fills.map(FitArcs(super::Detail::new(planning)));
        reads.bind(&paths.node, [OptionKey::WallResolution]);
        reads.switches(&paths.node, &[Switch::ArcFitting]);
        let stages = vec![
            StageView::layers(&groups),
            StageView::layers(&fills),
            StageView::layers(&paths),
        ];
        Self { paths, stages }
    }
}

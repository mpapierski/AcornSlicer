// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio's islands on its own 10 nm grid, from the loops of the mesh to the layers
//! that walls start from. The algorithms are in the `studio` crate.
use crate::stages::{CutDetails, SectionFrame, Tops};
use crate::native::{At, Drawing, Facts, Look, Results, Run, Show, StageResult, StageView};
use crate::{Contours, Fingerprint, geometry};
use clipper6::{ExPolygons, Polygon};
use pipeline::{Artifact, LayerId, LayerPort, LayerStack, Port, Result, Stage};
use std::ops::Range;
use std::sync::Arc;
use studio::{Flow, elephant_foot, slices};

/// Studio's `ExPolygons` in its order and with its start points, both of which decide what
/// later stages do. Centred on the object like Studio's.
#[derive(Clone, Debug, Default, Hash, PartialEq, Eq)]
pub struct Islands(pub ExPolygons);

impl Islands {
    pub(crate) fn bytes(&self) -> usize {
        self.0
            .iter()
            .flat_map(|island| island.contours())
            .map(|ring| size_of::<Polygon>() + ring.points.capacity() * size_of::<clipper6::Point>())
            .sum()
    }
}

/// `slice_mesh_ex()`: the material of the loops, closed and simplified.
#[derive(Hash)]
pub(crate) struct CloseCuts {
    /// Of the gaps that it closes, zero for none.
    pub radius_um: u32,
    /// Whether nearly straight corners go. Studio keeps them for its finest resolution.
    pub simplify: bool,
    pub frame: SectionFrame,
}

impl Stage for CloseCuts {
    type Input = (Artifact<Contours>, Artifact<CutDetails>);
    type Output = Islands;
    const NAME: &'static str = "Slice closing";
    const VERSION: u32 = 7;
    fn settings(&self) -> String {
        format!(
            "Nonzero winding · {} µm radius · 10 nm grid · {} · centre offset {:?} ticks",
            self.radius_um,
            if self.simplify { "simplify at 2.5 µm" } else { "every corner" },
            self.frame.origin()
        )
    }
    fn run(&self, (contours, detail): &Self::Input) -> Result<Islands> {
        let point = |p: crate::Point| {
            let [x, y] = self.frame.local(p).map(i32::try_from);
            Some(clipper6::Point { x: x.ok()?, y: y.ok()? })
        };
        let loops = detail
            .rings(contours)
            .into_iter()
            .map(|ring| Some(ring.into_iter().map(point).collect::<Option<Vec<_>>>()?.into()))
            .collect::<Option<Vec<Polygon>>>()
            .ok_or("Mesh exceeds the polygon coordinate range")?;
        let radius = f64::from(self.radius_um) / 1000.;
        let resolution = if self.simplify { 0.0025 } else { 0. };
        Ok(Islands(slices::close_loops(&loops, radius as f32, resolution)))
    }
    fn bytes(out: &Islands) -> usize {
        out.bytes()
    }
}

/// Narrower contours where the first layer spreads on the bed.
#[derive(Hash)]
pub(crate) struct Compensate {
    pub distance_um: u32,
    pub external: Flow,
}

impl Stage for Compensate {
    type Input = Islands;
    type Output = Islands;
    const NAME: &'static str = "Footprint";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        format!(
            "First layer · {:.3} mm elephant-foot compensation · {:.3} mm line",
            f64::from(self.distance_um) / 1000.,
            self.external.width
        )
    }
    fn run(&self, islands: &Islands) -> Result<Islands> {
        let distance = f64::from(self.distance_um) / 1000.;
        Ok(Islands(elephant_foot::compensate(&islands.0, self.external, distance)))
    }
    fn bytes(out: &Islands) -> usize {
        out.bytes()
    }
}

/// The layers after repairs at the bed.
#[derive(Hash)]
pub(crate) struct Repaired {
    /// What walls and fills are made of.
    slices: LayerStack<Islands>,
    /// The same without elephant-foot compensation, for contact between layers.
    outlines: LayerStack<Islands>,
    /// Those that are part of the object. Studio deletes empty ones at the top and, after the
    /// repairs, at the bottom.
    kept: Range<usize>,
    replaced: usize,
    /// `firstLayerReplacedBy`: whose islands the volume has at the bed, for the brim.
    bed: usize,
}

/// `fix_slicing_errors()`: layers near the bed that have no room for a line take the shape
/// of the first layer that has.
#[derive(Hash)]
pub(crate) struct RepairBottom {
    /// The widest external line of an object with a single layer and of one with more, in units.
    widest: [i32; 2],
}

impl RepairBottom {
    /// For external lines of these widths on the first layer and above.
    fn new([first, above]: [i32; 2]) -> Self {
        // Those above have no part in the key as long as the first one is wider.
        Self { widest: [first, first.max(above)] }
    }
}

impl Stage for RepairBottom {
    /// Slices before and after elephant-foot compensation, and how many layers are low.
    type Input =
        (Artifact<(Artifact<LayerStack<Islands>>, Artifact<LayerStack<Islands>>)>, Artifact<usize>);
    type Output = Repaired;
    const NAME: &'static str = "Bottom repair";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        let [single, more] = self.widest.map(|width| f64::from(width) / 100_000.);
        format!(
            "Replace layers below 1 mm without room for the widest line · {more:.3} mm · \
             {single:.3} mm in an object with a single layer"
        )
    }
    fn run(&self, (layers, low): &Self::Input) -> Result<Repaired> {
        let (closed, compensated) = &**layers;
        let schedule = closed.schedule();
        let top = closed.iter().rposition(|layer| !layer.0.is_empty()).map_or(0, |top| top + 1);
        let mut slices = compensated.to_vec();
        let mut outlines = slices.clone();
        if let (Some(first), Some(closed)) = (outlines.first_mut(), closed.first()) {
            *first = closed.clone();
        }
        let islands = compensated.iter().map(|layer| &layer.0);
        // Studio takes the widest line of the layers that there are.
        let widest = self.widest[usize::from(top > 1)];
        let repairs = slices::bottom_repairs(islands, **low, widest);
        let mut replaced = 0;
        for (i, repair) in repairs.iter().enumerate() {
            match *repair {
                slices::Repair::Keep => continue,
                slices::Repair::Outline => {}
                slices::Repair::CopyFrom(donor) => {
                    slices[i] = Artifact::new(Islands(slices::replaced(&compensated[donor].0)));
                    replaced += 1;
                }
            }
            outlines[i] = slices[i].clone();
        }
        let empty = |&i: &usize| slices[i].0.is_empty() || outlines[i].0.is_empty();
        let kept = (0..top).take_while(empty).count()..top;
        Ok(Repaired {
            slices: LayerStack::new(schedule.clone(), slices)?,
            outlines: LayerStack::new(schedule.clone(), outlines)?,
            bed: usize::from(!repairs.is_empty() && kept.len() > 1),
            kept,
            replaced,
        })
    }
    fn bytes(out: &Repaired) -> usize {
        // The other layers are shared with the stages before.
        let shared = 2 * out.slices.len() * size_of::<Artifact<Islands>>();
        shared + 2 * out.slices.iter().take(out.replaced).map(|layer| layer.bytes()).sum::<usize>()
    }
}

/// Finds what a layer was before and after the repairs.
struct Repairs {
    cut: LayerPort<Islands>,
    repaired: Port<Repaired>,
}

struct Repair<'a> {
    before: &'a Artifact<Islands>,
    after: &'a Artifact<Islands>,
    kept: &'a Range<usize>,
    layer: LayerId,
}

impl Results for Repairs {
    fn at<'a>(&self, run: &'a Run, At { layer, .. }: At) -> Option<StageResult<'a>> {
        let repaired = run.output(&self.repaired)?;
        let (after, outline) = (repaired.slices.at(layer)?, repaired.outlines.at(layer)?);
        let before = run.layer_output(&self.cut, layer)?;
        let kept = &repaired.kept;
        let digest = [after, outline].map(Artifact::fingerprint);
        let digest = Fingerprint::of(&(digest, kept.contains(&layer.0)));
        Some(StageResult::new(digest, Repair { before, after, kept, layer }))
    }
}

impl Repair<'_> {
    fn replaced(&self) -> bool {
        self.before.fingerprint() != self.after.fingerprint()
    }
}

impl Show for Repair<'_> {
    fn facts(&self, out: &mut Facts) {
        let Range { start, end } = self.kept;
        out.say("Layers of the object", format!("{}–{end}", start + 1));
        out.say("This layer", match (self.kept.contains(&self.layer.0), self.replaced()) {
            (false, _) => "Not a part of the object",
            (true, true) => "Has the shape of a layer above",
            (true, false) => "As it was cut",
        });
        self.after.facts(out);
    }
    fn draw(&self, out: &mut Drawing) {
        if self.replaced() {
            out.areas(Look::Void, &self.before.0);
        }
        self.after.draw(out);
    }
}

/// `Layer::make_slices()`: `lslices`, in the order in which a layer visits its islands.
#[derive(Hash)]
pub(crate) struct Outlines;

impl Stage for Outlines {
    type Input = Islands;
    type Output = Islands;
    const NAME: &'static str = "Islands";
    fn settings(&self) -> String {
        "Chained by their first points".into()
    }
    fn run(&self, islands: &Islands) -> Result<Islands> {
        Ok(Islands(slices::chain_islands(&islands.0)))
    }
    fn bytes(out: &Islands) -> usize {
        out.bytes()
    }
}

/// Rings without Studio's order, for the stages that have not been ported.
#[derive(Hash)]
pub(crate) struct Rings;

impl Stage for Rings {
    type Input = Islands;
    type Output = geometry::FineRegions;
    const NAME: &'static str = "Island rings";
    fn settings(&self) -> String {
        "Canonical material at 10 nm".into()
    }
    fn run(&self, islands: &Islands) -> Result<geometry::FineRegions> {
        let ring = |ring: &Polygon| {
            ring.points.iter().map(|p| [i64::from(p.x), i64::from(p.y)]).collect::<crate::Ring>()
        };
        let rings: Vec<_> = islands.0.iter().flat_map(|i| i.contours()).map(ring).collect();
        geometry::FineRegions::material(&rings)
    }
    fn bytes(out: &geometry::FineRegions) -> usize {
        out.bytes()
    }
}

/// Ports of one object.
#[derive(Clone)]
pub(crate) struct SliceBranch {
    /// Of all layers that get cut, also above the top of the object.
    pub tops: Port<Tops>,
    pub closed: LayerPort<Islands>,
    pub footprint: Arc<pipeline::Node>,
    pub repaired: StageView,
    /// The layer whose closed slices decide which islands get a brim.
    pub bed: Port<usize>,
    pub slices: LayerPort<Islands>,
    pub outlines: LayerPort<Islands>,
    /// The layers that Studio does not delete.
    pub kept: Port<Range<usize>>,
}

impl SliceBranch {
    pub(crate) fn build(
        tops: Port<Tops>,
        closed: LayerPort<Islands>,
        compensate: Option<Compensate>,
        external_widths: [i32; 2],
    ) -> Self {
        let compensated = match compensate {
            Some(stage) => closed.map_first_only(stage),
            None => closed.clone(),
        };
        let low = tops.derive("Low layers", |tops| slices::low_layers(&tops.print_z));
        let layers = closed.all().zip(&compensated.all());
        let repaired = layers.zip(&low).then(RepairBottom::new(external_widths));
        let outlines = repaired.project_layers(|r| &r.outlines).map(Outlines);
        Self {
            tops,
            footprint: compensated.node.clone(),
            repaired: StageView::new(
                &repaired.node,
                Repairs { cut: compensated.clone(), repaired: repaired.clone() },
            ),
            bed: repaired.derive("Layer at the bed", |r| r.bed),
            slices: repaired.project_layers(|r| &r.slices),
            kept: repaired.derive("Layers of the object", |r| r.kept.clone()),
            outlines,
            closed,
        }
    }

    /// With the slices and outlines of only those layers that Studio keeps. For all of its
    /// steps they start with the first layer of the object, whatever its height.
    pub(crate) fn of_object(&self) -> Self {
        Self {
            slices: self.slices.only(&self.kept),
            outlines: self.outlines.only(&self.kept),
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipper6::Point;
    use pipeline::LayerSchedule;

    fn square(size: i32) -> Islands {
        let points = [[0, 0], [size, 0], [size, size], [0, size]].map(|[x, y]| Point { x, y });
        Islands(vec![Polygon::from(points.to_vec()).into()])
    }

    #[test]
    fn empty_layers_at_the_ends_do_not_belong_to_the_object() {
        let schedule = LayerSchedule::new((1..=6).map(|i| 2000 * i).collect()).unwrap();
        let sizes = [0, 0, 80_000, 0, 80_000, 0];
        let islands = sizes.map(|size| Artifact::new(if size > 0 { square(size) } else { Islands::default() }));
        let layers = Artifact::new(LayerStack::new(schedule, islands.to_vec()).unwrap());
        let input = (Artifact::new((layers.clone(), layers)), Artifact::new(0));
        assert_eq!(RepairBottom::new([50_000; 2]).run(&input).unwrap().kept, 2..5);
    }

    /// So the outlines can stand for the slices if nothing else tells them apart.
    #[test]
    fn rings_do_not_depend_on_the_order_of_islands() {
        let block = |at: [i32; 2], size: i32| {
            let [x, y] = at;
            let corners = [[x, y], [x + size, y], [x + size, y + size], [x, y + size]];
            Polygon::from(corners.map(|[x, y]| Point { x, y }).to_vec())
        };
        let mut around = clipper6::ExPolygon::from(block([0, 0], 900_000));
        let mut hole = block([200_000, 200_000], 500_000);
        hole.points.reverse();
        around.holes.push(hole);
        // One is in the hole, and two are at the height of others.
        let others = [[400_000, 400_000], [1_000_000, 0], [1_000_000, 400_000], [-300_000, 0]];
        let islands: Vec<_> = std::iter::once(around)
            .chain(others.map(|at| block(at, 100_000).into()))
            .collect();
        let rings = |islands: &[_]| Rings.run(&Islands(islands.to_vec())).unwrap();
        let expected = Fingerprint::of(&rings(&islands));
        let chained = Outlines.run(&Islands(islands.clone())).unwrap().0;
        assert_ne!(chained, islands);
        assert_eq!(Fingerprint::of(&rings(&chained)), expected);
        for shift in 1..islands.len() {
            let mut turned = islands.clone();
            turned.rotate_left(shift);
            assert_eq!(Fingerprint::of(&rings(&turned)), expected);
            turned.reverse();
            assert_eq!(Fingerprint::of(&rings(&turned)), expected);
        }
    }

    /// Studio outlines a low layer without room for a line again even if it finds no better one.
    #[test]
    fn a_first_layer_without_room_has_the_outline_of_its_slices() {
        let repair = |first_um: u64, compensated: i32| {
            let tops_um = [first_um, first_um + 200, first_um + 400];
            let schedule = LayerSchedule::new(tops_um.to_vec()).unwrap();
            let layers = |first| {
                let layers = [first, 40_000, 40_000].map(|size| Artifact::new(square(size)));
                Artifact::new(LayerStack::new(schedule.clone(), layers.to_vec()).unwrap())
            };
            let tops: Vec<_> = tops_um.iter().map(|&um| um as f64 / 1000.).collect();
            let low = Artifact::new(slices::low_layers(&tops));
            let input = (Artifact::new((layers(80_000), layers(compensated))), low);
            RepairBottom::new([50_000; 2]).run(&input).unwrap()
        };
        let thin = repair(200, 45_000);
        assert_eq!((&*thin.outlines[0], thin.bed), (&square(45_000), 1));
        for kept in [repair(200, 70_000), repair(1000, 45_000)] {
            assert_eq!(*kept.outlines[0], square(80_000));
        }
    }

    /// Studio takes the widest line of the layers that there are, and those are only the ones up to
    /// the top of the object.
    #[test]
    fn a_single_layer_needs_room_only_for_its_own_line() {
        let width = |above: i32| {
            let islands = |first| {
                let above = if above > 0 { square(above) } else { Islands::default() };
                let layers = [square(first), above].map(Artifact::new).to_vec();
                let schedule = LayerSchedule::new(vec![2000, 4000]).unwrap();
                Artifact::new(LayerStack::new(schedule, layers).unwrap())
            };
            let input = (Artifact::new((islands(80_000), islands(45_000))), Artifact::new(2));
            let repaired = RepairBottom::new([40_000, 50_000]).run(&input).unwrap();
            repaired.outlines[0].0[0].contour.points.iter().map(|p| p.x).max().unwrap()
        };
        // Its own outline, that of the layer above, and that of its slices.
        assert_eq!([0, 60_000, 45_000].map(width), [80_000, 60_000, 45_000]);
    }
}

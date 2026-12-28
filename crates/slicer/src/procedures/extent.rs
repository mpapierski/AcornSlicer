// SPDX-License-Identifier: AGPL-3.0-only
//! What procedures ask about the objects rather than about their paths: how many layers they
//! have, and which part of the bed the printer has to probe.
use crate::native::BrimAreas;
use crate::slices::SliceBranch;
use crate::stages::{Source, Tops};
use crate::{Islands, Placement, Planning, Regions, Sequence, native::one_by_one};
use clipper6::EPSILON;
use mesh::{Aabb, ObjectFrame, ObjectId};
use pipeline::{Artifact, LayerId, LayerPort, Port, Result, Stage};
use std::hash::{Hash, Hasher};
use std::ops::Range;

/// The rectangle of the leveling placeholders in millimetres, in the doubles that Studio
/// computes. The last printed digit depends on them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProbeArea {
    pub min: [f64; 2],
    pub max: [f64; 2],
}

impl Hash for ProbeArea {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { min, max } = *self;
        [min, max].map(|p| p.map(f64::to_bits)).hash(h);
    }
}

impl ProbeArea {
    #[must_use]
    pub fn size(&self) -> [f64; 2] {
        std::array::from_fn(|i| self.max[i] - self.min[i])
    }

    /// `BoundingBoxf::merge()`
    fn merge(self, other: Self) -> Self {
        Self {
            min: std::array::from_fn(|i| self.min[i].min(other.min[i])),
            max: std::array::from_fn(|i| self.max[i].max(other.max[i])),
        }
    }
}

/// The layers of one object.
#[derive(Clone, Debug, Default, Hash)]
struct Stack {
    /// Empty layers at the top are not part of the object.
    tops: Tops,
    /// Layers at the bottom that are not, either.
    deleted: usize,
}

impl Stack {
    fn new(tops: &Tops, kept: &Range<usize>) -> Self {
        Self {
            tops: Tops { print_z: tops.print_z[..kept.end].to_vec(), truncated: tops.truncated },
            deleted: kept.start,
        }
    }

    fn layers(&self) -> &[f64] {
        &self.tops.print_z[self.deleted..]
    }

    fn print_z(&self, layer: usize) -> Option<f64> {
        self.layers().get(layer.checked_sub(self.deleted)?).copied()
    }
}

/// The highest layer of some objects, and the `print_z` of each. A layer of several objects has
/// that of the first which reaches it, since the last bits can differ. One that no object has is
/// not printed.
fn heights(objects: &[&Stack]) -> Tops {
    let highest = objects.iter().map(|own| own.tops.print_z.len()).max().unwrap_or(0);
    let print_z = |layer| objects.iter().find_map(|own| own.print_z(layer)).unwrap_or(0.);
    Tops { print_z: (0..highest).map(print_z).collect(), truncated: false }
}

/// The layers of the plate.
#[derive(Debug, Default, Hash)]
pub(crate) struct Layers {
    /// Of the plate, and of each object if they are printed one after another.
    tops: Tops,
    own: Vec<(ObjectId, Tops)>,
    /// `m_layer_count`: also layers on which nothing is printed.
    pub count: usize,
    /// `max_print_z`: the top of the highest layer, rounded up to millimetres.
    pub height_mm: i32,
}

impl Layers {
    fn new(objects: &[Artifact<Stack>], ids: &[ObjectId], sequence: Sequence) -> Self {
        let one_by_one = one_by_one(sequence, objects.len());
        let count = if one_by_one {
            objects.iter().map(|own| distinct(own.layers().to_vec())).sum()
        } else {
            distinct(objects.iter().flat_map(|own| own.layers()).copied().collect())
        };
        let own = if one_by_one {
            ids.iter().zip(objects).map(|(&id, own)| (id, heights(&[own]))).collect()
        } else {
            vec![]
        };
        let tops = heights(&objects.iter().map(|own| &**own).collect::<Vec<_>>());
        let ends = objects.iter().filter_map(|own| own.layers().last().copied());
        Self { tops, own, count, height_mm: ends.fold(0., f64::max).ceil() as i32 }
    }

    fn tops(&self, object: Option<ObjectId>) -> &Tops {
        let own = self.own.iter().find(|(id, _)| Some(*id) == object);
        own.map_or(&self.tops, |(_, tops)| tops)
    }

    /// `object` is the one that is printed by itself.
    pub(crate) fn print_z(&self, object: Option<ObjectId>, layer: LayerId) -> Result<f64> {
        let print_z = self.tops(object).print_z.get(layer.0).copied();
        print_z.ok_or_else(|| "A printed layer has no height".into())
    }

    /// The top of a layer and its height in micrometres.
    pub(crate) fn plane_um(&self, object: Option<ObjectId>, layer: LayerId) -> Result<(i64, u32)> {
        let [below, top] = self.tops(object).span(layer.0).ok_or("A printed layer has no height")?;
        let [below, top] = [below, top].map(|z| (z * 1000.).round() as i64);
        Ok((top, (top - below) as u32))
    }
}

/// Heights that `_do_export()` counts: those numerically very close are one.
fn distinct(mut heights: Vec<f64>) -> usize {
    heights.sort_by(f64::total_cmp);
    heights.dedup();
    heights.len() - heights.windows(2).filter(|z| (z[0] - z[1]).abs() < EPSILON).count()
}

/// How an object stands on the bed.
struct Foot {
    /// Of the mesh, in its own coordinates.
    bounds: Option<Aabb>,
    /// `lslices` of the first layer.
    islands: Option<Artifact<Islands>>,
}

impl Hash for Foot {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { bounds, islands } = self;
        bounds.map(|Aabb { min, max }| [min, max].map(|p| p.map(f32::to_bits))).hash(h);
        islands.hash(h);
    }
}

/// The two inputs of an object.
pub(crate) struct Extent {
    object: ObjectId,
    layers: Port<Stack>,
    foot: Port<Foot>,
}

impl Extent {
    /// `islands` are missing on the coarse grid, where the model's own box has to do.
    pub(crate) fn new(
        object: ObjectId,
        mesh: &Port<Source>,
        tops: &Port<Tops>,
        islands: Option<&SliceBranch>,
        regions: &LayerPort<Regions>,
    ) -> Self {
        let Some(slices) = islands else {
            return Self {
                object,
                layers: regions.all().zip(tops).derive("Layers of the object", |(layers, tops)| {
                    let filled = |layer: &Artifact<Regions>| !layer.is_empty();
                    let top = layers.iter().rposition(filled).map_or(0, |top| top + 1);
                    Stack::new(tops, &(layers.iter().position(filled).unwrap_or(top)..top))
                }),
                foot: mesh.derive("Model on the bed", |mesh| Foot { bounds: mesh.bounds, islands: None }),
            };
        };
        let islands = slices.of_object().outlines.all();
        Self {
            object,
            layers: slices
                .kept
                .zip(tops)
                .derive("Layers of the object", |(kept, tops)| Stack::new(tops, kept)),
            foot: mesh.zip(&islands).derive("Model on the bed", |(mesh, layers)| Foot {
                bounds: mesh.bounds,
                islands: layers.first().cloned(),
            }),
        }
    }
}

type Objects = (Artifact<Vec<Artifact<Foot>>>, Artifact<Vec<Placement>>);

/// `first_layer_projection()`: the boxes of the models and of the first layer's hull, in the
/// coordinates of the machine.
#[derive(Hash)]
struct Project {
    /// Where the bed starts there.
    origin_um: crate::Point,
}

impl Stage for Project {
    type Input = (Artifact<Objects>, Artifact<BrimAreas>);
    type Output = Option<ProbeArea>;
    const NAME: &'static str = "Leveling area";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Models, first-layer islands and brims".into()
    }
    fn run(&self, (objects, brims): &Self::Input) -> Result<Self::Output> {
        let (feet, placements) = &**objects;
        let mut boxes = Vec::with_capacity(feet.len() + 1);
        let mut islands = Vec::new();
        for (foot, placement) in feet.iter().zip(placements.iter()) {
            if let Some(bounds) = foot.bounds {
                let offset = placement.source_offset_on(self.origin_um);
                let [min, max] = ObjectFrame::new(bounds).instance_bounds(bounds, offset);
                boxes.push(ProbeArea { min, max });
            }
            let shift = placement.shift_on(self.origin_um)?;
            for island in foot.islands.iter().flat_map(|layer| &layer.0) {
                let mut contour = island.contour.clone();
                clipper6::multi_point::translate(&mut contour.points, shift);
                islands.push(contour);
            }
        }
        let hull = studio::brim::first_layer_hull(islands, brims.0.as_deref()).bounding_box();
        if hull.defined {
            let mm = |p: clipper6::Point| [p.x, p.y].map(|v| studio::unscale(v.into()));
            boxes.push(ProbeArea { min: mm(hull.min), max: mm(hull.max) });
        }
        Ok(boxes.into_iter().reduce(ProbeArea::merge))
    }
    fn bytes(_: &Self::Output) -> usize {
        size_of::<Self::Output>()
    }
}

/// Values of the whole plate.
pub(crate) struct PlateExtent {
    pub(crate) layers: Port<Layers>,
    pub(super) leveling: Port<Option<ProbeArea>>,
}

impl PlateExtent {
    pub(crate) fn build(
        objects: Vec<Extent>,
        placements: &Port<Vec<Placement>>,
        brims: &Port<BrimAreas>,
        planning: &Planning,
    ) -> Self {
        let sequence = planning.sequence;
        let area = Project { origin_um: planning.job.firmware.origin_um };
        let ids: Vec<_> = objects.iter().map(|o| o.object).collect();
        let (stacks, feet) = objects.into_iter().map(|o| (o.layers, o.foot)).unzip();
        Self {
            layers: Port::gather(stacks)
                .derive("Layers of the plate", move |objects| Layers::new(objects, &ids, sequence)),
            leveling: Port::gather(feet).zip(placements).zip(brims).then(area),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stages::MakeLayers;
    use clipper6::{ExPolygon, ExPolygons, Point};
    use mesh::ObjectId;

    /// Some layers of an object of 1.6 mm.
    fn tops(kept: Range<usize>) -> Artifact<Stack> {
        let top = Some(1.6_f64.to_bits());
        let heights = mesh::SliceSettings::default().into();
        let section_z = crate::SectionZ::Centered;
        let tops = MakeLayers { section_z, heights, least_um: 80 }.run(&top).unwrap();
        Artifact::new(Stack::new(&tops, &kept))
    }

    #[test]
    fn layer_count_leaves_out_what_studio_deletes() {
        let layers = |objects: &[_], sequence| Layers::new(objects, &[ObjectId(1), ObjectId(2)], sequence);
        let one = |tops| layers(&[tops], Sequence::ByLayer);
        assert_eq!(one(tops(0..6)).count, 6);
        assert_eq!(one(tops(2..6)).count, 4);
        assert_eq!(one(tops(3..3)).count, 0);

        // Layers at the same height are one, unless each object has its own.
        let two = [tops(0..6), tops(1..4)];
        assert_eq!(layers(&two, Sequence::ByLayer).count, 6);
        assert_eq!(layers(&two, Sequence::ByObject).count, 9);
        assert_eq!(layers(&[], Sequence::ByLayer).count, 0);
    }

    #[test]
    fn heights_are_added_up_in_doubles() {
        let layers = Layers::new(&[tops(0..6)], &[ObjectId(1)], Sequence::ByLayer);
        assert_eq!(layers.print_z(None, LayerId(2)).unwrap(), 0.6000000000000001);
        assert!(layers.print_z(None, LayerId(6)).is_err());
        assert_eq!(layers.plane_um(None, LayerId(2)), Ok((600, 200)));
        assert_eq!(layers.height_mm, 2);
        // Heights closer than EPSILON are one layer.
        assert_eq!(distinct(vec![0.4, 0.2, 0.20005, 0.2]), 2);
        assert_eq!(distinct(vec![0.2, 0.2002]), 2);
    }

    #[test]
    fn objects_printed_one_by_one_have_their_own_layers() {
        let ids = [ObjectId(4), ObjectId(7)];
        let layers = |sequence| Layers::new(&[tops(0..2), tops(0..6)], &ids, sequence);
        let own = layers(Sequence::ByObject);
        assert!(own.print_z(Some(ids[0]), LayerId(2)).is_err());
        assert_eq!(own.print_z(Some(ids[1]), LayerId(2)), Ok(0.6000000000000001));
        assert_eq!(layers(Sequence::ByLayer).print_z(None, LayerId(2)), Ok(0.6000000000000001));
    }

    fn square([x, y]: [i32; 2], [u, v]: [i32; 2]) -> ExPolygon {
        let corners = [[x, y], [u, y], [u, v], [x, v]].map(|[x, y]| Point { x, y });
        ExPolygon { contour: corners.to_vec().into(), holes: vec![] }
    }

    fn project(
        objects: &[(Aabb, Option<ExPolygon>, [f64; 2])],
        brims: Option<Vec<ExPolygons>>,
    ) -> Option<ProbeArea> {
        project_on([0; 2], objects, brims)
    }

    /// `objects` are the bounds, the island around the centre in ticks and the offset.
    fn project_on(
        origin_um: crate::Point,
        objects: &[(Aabb, Option<ExPolygon>, [f64; 2])],
        brims: Option<Vec<ExPolygons>>,
    ) -> Option<ProbeArea> {
        let foot = |(bounds, island, _): &(_, Option<ExPolygon>, _)| {
            let islands = island.iter().map(|i| Artifact::new(Islands(vec![i.clone()]))).next();
            Artifact::new(Foot { bounds: Some(*bounds), islands })
        };
        let place = |(i, (_, _, offset)): (usize, &(_, _, _))| {
            Placement::new(ObjectId(i as u64 + 1), *offset)
        };
        let feet = Artifact::new(objects.iter().map(foot).collect::<Vec<_>>());
        let placements = Artifact::new(objects.iter().enumerate().map(place).collect::<Vec<_>>());
        let input = (Artifact::new((feet, placements)), Artifact::new(BrimAreas(brims)));
        Project { origin_um }.run(&input).unwrap()
    }

    #[test]
    fn leveling_area_has_the_doubles_of_the_model() {
        // Computed with the same expressions in C++.
        let bounds = Aabb { min: [0.1, -3.3, 0.], max: [12.5, 7.4, 5.] };
        let area = project(&[(bounds, None, [118.12345, 64.5])], None).unwrap();
        assert_eq!(area.min, [118.22344971464277, 61.19999969005585]);
        assert_eq!(area.max, [130.6234498100102, 71.89999997615814]);
        assert_eq!(area.size(), [12.400000095367417, 10.700000286102295]);
        assert_eq!(project(&[], None), None);
    }

    #[test]
    fn leveling_area_reaches_around_the_first_layer_and_its_brims() {
        let bounds = Aabb { min: [-5., -5., 0.], max: [5., 5., 5.] };
        let inside = square([-480_000, -480_000], [480_000, 480_000]);
        // The first layer is smaller than the model above it.
        let model = ProbeArea { min: [115., 65.], max: [125., 75.] };
        let object = (bounds, Some(inside), [120., 70.]);
        assert_eq!(project(std::slice::from_ref(&object), None), Some(model));

        let brim = ExPolygon {
            contour: square([11_000_000, 6_400_000], [13_300_000, 7_300_123]).contour,
            holes: vec![square([11_510_000, 6_510_000], [12_490_000, 7_290_000]).contour],
        };
        let area = project(std::slice::from_ref(&object), Some(vec![vec![brim.clone()]])).unwrap();
        assert_eq!(area.min, [110.00000000000001, 64.]);
        assert_eq!(area.max, [133., 75.]);
        // Brims are where they are for the machine, and so is the area.
        let area = project_on([-20_000, 5_000], std::slice::from_ref(&object), Some(vec![vec![brim]]));
        assert_eq!(area, Some(ProbeArea { min: [95., 64.], max: [133., 80.] }));

        // An island that sticks out counts without a brim. The shift loses a tick.
        let wide = square([-600_000, -100_000], [600_000, 100_000]);
        let other = (bounds, Some(wide), [150., 70.]);
        let area = project(&[object, other], Some(vec![])).unwrap();
        let end = f64::from(14_999_999 + 600_000) * 0.00001;
        assert_eq!((area.min, area.max), ([115., 65.], [end, 75.]));
    }
}

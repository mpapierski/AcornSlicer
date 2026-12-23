// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio's islands on its own 10 nm grid, from the loops of the mesh to the layers
//! that walls start from. The algorithms are in the `studio` crate.
use crate::stages::{CutDetails, SectionFrame, Tops};
use crate::{Contours, geometry};
use clipper6::{ExPolygons, Polygon};
use pipeline::{Artifact, LayerPort, LayerStack, Port, Result, Stage};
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
    pub radius_um: u32,
    pub frame: SectionFrame,
}

impl Stage for CloseCuts {
    type Input = (Artifact<Contours>, Artifact<CutDetails>);
    type Output = Islands;
    const NAME: &'static str = "Slice closing";
    const VERSION: u32 = 6;
    fn settings(&self) -> String {
        format!(
            "Nonzero winding · {} µm radius · 10 nm grid · simplify at 2.5 µm · centre offset {:?} ticks",
            self.radius_um,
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
        Ok(Islands(slices::close_loops(&loops, radius as f32, 0.0025)))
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
    /// Whether the layer is part of the object: `slice_volumes()` removes empty ones at the top.
    exists: LayerStack<bool>,
    layers: usize,
    replaced: usize,
    /// `firstLayerReplacedBy`: whose islands the volume has at the bed, for the brim.
    bed: usize,
}

/// `fix_slicing_errors()`: layers near the bed that have no room for a line take the shape
/// of the first layer that has.
#[derive(Hash)]
pub(crate) struct RepairBottom {
    /// The widest external line of any layer, in units.
    pub external_width: i32,
}

impl Stage for RepairBottom {
    /// Slices before and after elephant-foot compensation, and how many layers are low.
    type Input =
        (Artifact<(Artifact<LayerStack<Islands>>, Artifact<LayerStack<Islands>>)>, Artifact<usize>);
    type Output = Repaired;
    const NAME: &'static str = "Bottom repair";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        let width = f64::from(self.external_width) / 100_000.;
        format!("Replace layers below 1 mm without room for a {width:.3} mm line")
    }
    fn run(&self, (layers, low): &Self::Input) -> Result<Repaired> {
        let (closed, compensated) = &**layers;
        let schedule = closed.schedule();
        let layers = closed.iter().rposition(|layer| !layer.0.is_empty()).map_or(0, |top| top + 1);
        let exists = (0..closed.len()).map(|i| Artifact::new(i < layers)).collect();
        let mut slices = compensated.to_vec();
        let mut outlines = slices.clone();
        if let (Some(first), Some(closed)) = (outlines.first_mut(), closed.first()) {
            *first = closed.clone();
        }
        let islands = compensated.iter().map(|layer| &layer.0);
        let repairs = slices::bottom_repairs(islands, **low, self.external_width);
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
        Ok(Repaired {
            slices: LayerStack::new(schedule.clone(), slices)?,
            outlines: LayerStack::new(schedule.clone(), outlines)?,
            exists: LayerStack::new(schedule.clone(), exists)?,
            layers,
            replaced,
            bed: usize::from(!repairs.is_empty() && layers > 1),
        })
    }
    fn bytes(out: &Repaired) -> usize {
        // The other layers are shared with the stages before.
        let shared = 3 * out.slices.len() * size_of::<Artifact<Islands>>();
        shared + 2 * out.slices.iter().take(out.replaced).map(|layer| layer.bytes()).sum::<usize>()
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
pub(crate) struct SliceBranch {
    /// Of all layers that get cut, also above the top of the object.
    pub tops: Port<Tops>,
    pub closed: LayerPort<Islands>,
    pub footprint: Arc<pipeline::Node>,
    pub repaired: Arc<pipeline::Node>,
    /// The layer whose closed slices decide which islands get a brim.
    pub bed: Port<usize>,
    pub slices: LayerPort<Islands>,
    pub outlines: LayerPort<Islands>,
    /// The outlines, or none above the top of the object.
    pub present: LayerPort<Option<Artifact<Islands>>>,
    /// Up to the top of the object.
    pub layers: Port<usize>,
}

impl SliceBranch {
    pub(crate) fn build(
        tops: Port<Tops>,
        closed: LayerPort<Islands>,
        compensate: Option<Compensate>,
        external_width: i32,
    ) -> Self {
        let compensated = match compensate {
            Some(stage) => closed.map_first_only(stage),
            None => closed.clone(),
        };
        let low = tops.derive("Low layers", |tops| slices::low_layers(&tops.print_z));
        let layers = closed.all().zip(&compensated.all());
        let repaired = layers.zip(&low).then(RepairBottom { external_width });
        let outlines = repaired.project_layers(|r| &r.outlines).map(Outlines);
        let exists = repaired.project_layers(|r| &r.exists);
        Self {
            tops,
            footprint: compensated.node.clone(),
            repaired: repaired.node.clone(),
            bed: repaired.derive("Layer at the bed", |r| r.bed),
            slices: repaired.project_layers(|r| &r.slices),
            present: outlines.zip(&exists).derive("Islands of the object", |(islands, exists)| {
                exists.then(|| islands.clone())
            }),
            layers: repaired.derive("Layers of the object", |r| r.layers),
            outlines,
            closed,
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

    /// Studio outlines a low layer without room for a line again even if it finds no better one.
    #[test]
    fn a_first_layer_without_room_has_the_outline_of_its_slices() {
        let repair = |first_um: u64, compensated: i32| {
            let schedule = LayerSchedule::new(vec![first_um, first_um + 200, first_um + 400]).unwrap();
            let layers = |first| {
                let layers = [first, 40_000, 40_000].map(|size| Artifact::new(square(size)));
                Artifact::new(LayerStack::new(schedule.clone(), layers.to_vec()).unwrap())
            };
            let input = (layers(80_000), layers(compensated));
            RepairBottom { external_width: 50_000 }.run(&input).unwrap()
        };
        let thin = repair(200, 45_000);
        assert_eq!((&*thin.outlines[0], thin.bed), (&square(45_000), 1));
        for kept in [repair(200, 70_000), repair(1000, 45_000)] {
            assert_eq!(*kept.outlines[0], square(80_000));
        }
    }
}

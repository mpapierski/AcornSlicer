//! What Studio knows of the print head and the rods while objects are printed one after another.
use super::{Artifact, ToolheadClearance, WarningKind};
use crate::stages::Source;
use clipper6::{Point, Polygon};
use mesh::{ObjectId, PlateObject};
use pipeline::{Port, Result, Stage};
use studio::clearance::{Hit, Reach, Standing};

/// The outline of the convex hull of a model from above, in Studio's units.
#[derive(Hash)]
pub(crate) struct Outline;

impl Stage for Outline {
    type Input = Source;
    type Output = Polygon;
    const NAME: &'static str = "Outline for the print head";
    fn settings(&self) -> String {
        "Convex · from above".into()
    }
    fn run(&self, source: &Source) -> Result<Polygon> {
        let Some(bounds) = source.bounds else { return Ok(Polygon::default()) };
        let [x, y, _] = mesh::ObjectFrame::new(bounds).center();
        Ok(studio::arrange::outline(&source.mesh.surface().vertices, [x, y]))
    }
    fn bytes(outline: &Polygon) -> usize {
        outline.points.capacity() * size_of::<Point>()
    }
}

/// Where each object is, and how high, in the order in which they are printed.
#[derive(Hash)]
pub(super) struct Rule {
    clearance: ToolheadClearance,
    objects: Vec<(ObjectId, [i32; 2], u64)>,
}

impl Rule {
    pub fn new<'a>(objects: impl Iterator<Item = &'a PlateObject>, clearance: ToolheadClearance) -> Self {
        let place = |o: &PlateObject| {
            // There is one zero, as in the key of the mesh.
            let height = o.offset[2] + f64::from(o.local_bounds.max[2]) + 0.;
            (o.id, [o.offset[0], o.offset[1]].map(|mm| studio::scale(mm) as i32), height.to_bits())
        };
        Self { clearance, objects: objects.map(place).collect() }
    }

    /// Each finished object that is in the way of a later one.
    pub fn warnings(&self, outlines: &[Artifact<Polygon>]) -> Result<Vec<(ObjectId, WarningKind)>> {
        let Self { clearance: c, objects } = self;
        if outlines.len() != objects.len() {
            return Err("Missing outline of an object".into());
        }
        let mm = |um: u32| f64::from(um) / 1000.;
        let reach = Reach {
            head: mm(c.radius_um),
            nozzle: mm(c.nozzle_height_um),
            rods: mm(c.gantry_height_um),
            rods_away: mm(c.rod_distance_um),
            lid: mm(c.lid_height_um),
        };
        let standing: Vec<_> = outlines
            .iter()
            .zip(objects)
            .map(|(hull, &(_, [x, y], height))| Standing {
                hull,
                offset: Point { x, y },
                height: f64::from_bits(height),
            })
            .collect();
        let hits = studio::clearance::hits(&standing, &reach).into_iter();
        Ok(hits
            .map(|(finished, later, hit)| {
                let obstacle = objects[finished].0;
                let kind = match hit {
                    Hit::Head => WarningKind::Toolhead { obstacle },
                    Hit::Rods => WarningKind::Gantry { obstacle },
                };
                (objects[later].0, kind)
            })
            .collect())
    }
}

/// Only for objects that are printed one after another.
pub(crate) fn outlines(meshes: Vec<Port<Source>>) -> Port<Vec<Artifact<Polygon>>> {
    Port::gather(meshes.into_iter().map(|mesh| mesh.then(Outline)).collect())
}

//! Whether a finished object is in the way while others are printed. Studio's rule for the head and
//! the rods decides whether a plate can be printed one object after another. It does not look at the
//! paths, of which one can go through a finished object, so that is a note of its own.
use super::{Artifact, ToolheadClearance, WarningKind, area};
use crate::stages::Source;
use crate::{Position, Ring};
use clipper6::{Point, Polygon};
use mesh::{ObjectId, PlateObject};
use pipeline::{Port, Result, Stage};
use std::collections::HashMap;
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
#[derive(Clone, Hash)]
pub(super) struct Rule {
    pub clearance: ToolheadClearance,
    objects: Vec<Object>,
}

/// With its offset in units and the bits of `ObjectFrame::top_and_size()`.
type Object = (ObjectId, [i32; 2], [u64; 2]);
const UNITS_PER_UM: i64 = 100;

impl Rule {
    pub fn new<'a>(objects: impl Iterator<Item = &'a PlateObject>, clearance: ToolheadClearance) -> Self {
        let place = |o: &PlateObject| {
            let heights = mesh::ObjectFrame::new(o.local_bounds).top_and_size(o.local_bounds);
            let offset = o.offset.map(|mm| studio::scale(mm) as i32);
            (o.id, offset, heights.map(f64::to_bits))
        };
        Self { clearance, objects: objects.map(place).collect() }
    }

    /// Everything for which Studio refuses the plate.
    pub fn warnings(
        &self,
        outlines: &[Artifact<Polygon>],
        excluded: &[Ring],
    ) -> Result<Vec<(ObjectId, WarningKind)>> {
        let Self { clearance: c, objects } = self;
        if outlines.len() != objects.len() {
            return Err("Missing outline of an object".into());
        }
        let unit = |um: i64| (um * UNITS_PER_UM) as i32;
        let area = |ring: &Ring| Polygon {
            points: ring.iter().map(|&[x, y]| Point { x: unit(x), y: unit(y) }).collect(),
        };
        let excluded: Vec<_> = excluded.iter().map(area).collect();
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
            .map(|(hull, &(_, [x, y], heights))| {
                let [height, depth] = heights.map(f64::from_bits);
                Standing { hull, offset: Point { x, y }, height, depth }
            })
            .collect();
        let on_area = std::iter::zip(&standing, objects).filter(|(object, _)| object.is_on(&excluded));
        let hits = studio::clearance::hits(&standing, &reach).into_iter().map(|(finished, later, hit)| {
            let obstacle = objects[finished].0;
            let kind = match hit {
                Hit::Head => WarningKind::Toolhead { obstacle },
                Hit::Rods => WarningKind::Gantry { obstacle },
            };
            (objects[later].0, kind)
        });
        Ok(on_area.map(|(_, &(id, ..))| (id, WarningKind::ExcludedArea)).chain(hits).collect())
    }

    /// The outline of each object, where it stands.
    pub fn rings(&self, outlines: &[Artifact<Polygon>]) -> HashMap<ObjectId, Ring> {
        let um = |units: i32, by: i32| (i64::from(units) + i64::from(by)) / UNITS_PER_UM;
        let ring = |(hull, &(id, [x, y], _)): (&Artifact<Polygon>, &Object)| {
            (id, hull.points.iter().map(|p| [um(p.x, x), um(p.y, y)]).collect())
        };
        outlines.iter().zip(&self.objects).map(ring).collect()
    }
}

/// Whether a line goes through a finished object below its `top`: the line of the tip of the nozzle,
/// without any width. The object counts as filled up to its convex `outline`, which goes
/// counter-clockwise.
pub(super) fn goes_through(outline: &[crate::Point], top: i64, from: Position, to: Position) -> bool {
    if outline.is_empty() || from[2].min(to[2]) >= top {
        return false;
    }
    let (mut enter, mut exit) = (0_f64, 1_f64);
    for (a, b) in area::edges(outline) {
        let inside = |p: Position| {
            (b[0] - a[0]) * (p[1] as f64 - a[1]) - (b[1] - a[1]) * (p[0] as f64 - a[0])
        };
        let (first, last) = (inside(from), inside(to));
        if first <= 0. && last <= 0. {
            return false;
        }
        let crossing = first / (first - last);
        if first < 0. {
            enter = enter.max(crossing);
        } else if last < 0. {
            exit = exit.min(crossing);
        }
    }
    let z = |t: f64| from[2] as f64 + (to[2] - from[2]) as f64 * t;
    enter < exit && z(enter).min(z(exit)) < top as f64
}

/// Only for objects that are printed one after another.
pub(crate) fn outlines(meshes: Vec<Port<Source>>, reads: &mut crate::reads::Reads) -> Port<Vec<Artifact<Polygon>>> {
    let outlines = meshes.into_iter().map(|mesh| {
        let outline = mesh.then(Outline);
        // The setting decides whether the stage is there.
        reads.switches(&outline.node, &[crate::Switch::PrintSequence]);
        outline
    });
    Port::gather(outlines.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_goes_through_an_object_only_below_its_top() {
        let outline = [[1000, 1000], [2000, 1000], [2000, 2000], [1000, 2000]];
        let through = |from, to| goes_through(&outline, 2000, from, to);
        // Both ends are beside the object.
        assert!(through([0, 1500, 900], [3000, 1500, 900]));
        assert!(!through([0, 1500, 2000], [3000, 1500, 2000]));
        // Along a side, and around a corner.
        assert!(!through([0, 1000, 900], [3000, 1000, 900]));
        assert!(through([0, 1001, 900], [3000, 1001, 900]));
        assert!(!through([0, 1900, 500], [1900, 0, 500]));
        assert!(through([0, 2100, 500], [2100, 0, 500]));
        // The height counts where the line is above the object: it sinks behind it, or before.
        assert!(!through([0, 1500, 4000], [3000, 1500, 1000]));
        assert!(through([0, 1500, 3800], [3000, 1500, 800]));
        // Down onto it, and down to its top.
        assert!(through([1500, 1500, 3000], [1500, 1500, 1999]));
        assert!(!through([1500, 1500, 3000], [1500, 1500, 2000]));
        assert!(!goes_through(&[], 2000, [0; 3], [3000, 1500, 900]));
    }
}

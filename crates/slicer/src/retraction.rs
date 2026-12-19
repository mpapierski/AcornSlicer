//! A retraction exception is proved locally, then matched to an actual
//! directed move on the plate. The XY path and deposit order never change.
use crate::{
    Branch, Fill, InfillPaths, LayerStack, LocalOrder, LocalPath, MoveKind, Planning, Point, PrintPlan,
    Regions, RetractionPlan, RetractionSettings, Ring, Segment, Travel, WallPaths, geometry::cross,
    validation::area::distance2,
};
use mesh::{ObjectId, Plate};
use pipeline::{Artifact, Port, Result, Stage};
use std::collections::BTreeMap;

impl Planning {
    pub fn check_infill_links(&self) -> bool {
        self.reduce_infill_retraction && self.travel == Travel::Direct
    }
}

// Limit time spent moving under pressure even in a large internal cavity.
const MAX_LENGTH_UM: i64 = 10_000;

#[derive(Default, Hash)]
pub struct InfillLinks {
    pub candidates: usize,
    pub long: usize,
    pub outside: usize,
    pub near_wall: usize,
    pub eligible: Vec<Segment>,
}

fn edges(ring: &Ring) -> impl Iterator<Item = (Point, Point)> {
    ring.iter().copied().zip(ring.iter().copied().cycle().skip(1))
}

fn crosses([a, b]: Segment, c: Point, d: Point) -> bool {
    cross(a, b, c).signum() * cross(a, b, d).signum() < 0
        && cross(c, d, a).signum() * cross(c, d, b).signum() < 0
}

// Exact closed-set containment on the micron grid. The open segment
// may follow a single boundary edge. Reject even a vertex in its interior
// (a reflex corner could otherwise hide an excursion through a hole).
// With no boundary transitions, the midpoint decides the entire span.
fn contained(area: &Regions, s @ [a, b]: Segment) -> bool {
    let y2 = a[1] + b[1];
    let mut inside = false;
    let mut boundary = false;
    for (c, d) in area.iter().flat_map(edges) {
        if crosses(s, c, d)
            || (c != a
                && c != b
                && cross(a, b, c) == 0
                && (0..2).all(|i| (a[i].min(b[i])..=a[i].max(b[i])).contains(&c[i])))
        {
            return false;
        }
        let side = cross(c, d, a) + cross(c, d, b);
        if side == 0 && (0..2).all(|i| (2 * c[i].min(d[i])..=2 * c[i].max(d[i])).contains(&(a[i] + b[i]))) {
            boundary = true;
        }
        if (2 * c[1] > y2) != (2 * d[1] > y2) && (side > 0) == (d[1] > c[1]) {
            inside = !inside;
        }
    }
    inside || boundary
}

// The infill boundary includes wall overlap. Also check the actual
// simplified wall paths. Stay out of the outer bead and away from the
// inner centreline, including at the endpoints of the travel.
fn clear(walls: &WallPaths, s @ [a, b]: Segment) -> bool {
    let xy = |p: Point| p.map(|x| x as f64);
    !walls.loops.is_empty()
        && walls.loops.iter().all(|w| {
            let margin = if w.depth == 0 {
                (w.width_um + 1) / 2
            } else {
                (w.width_um + 3) / 4
            };
            edges(&w.points).all(|(c, d)| {
                if (0..2).any(|i| {
                    a[i].max(b[i]) + margin < c[i].min(d[i]) || c[i].max(d[i]) + margin < a[i].min(b[i])
                }) {
                    return true;
                }
                !crosses(s, c, d)
                    && [(a, c, d), (b, c, d), (c, a, b), (d, a, b)]
                        .iter()
                        .all(|&(p, q, r)| distance2(xy(p), xy(q), xy(r)) > (margin as f64).powi(2))
            })
        })
}

#[derive(Hash)]
pub(crate) struct CheckLinks {
    pub enclosed: bool,
}
impl Stage for CheckLinks {
    type Input = (
        Artifact<(Artifact<LocalOrder>, Artifact<InfillPaths>)>,
        Artifact<(Artifact<Regions>, Artifact<WallPaths>)>,
    );
    type Output = InfillLinks;
    const NAME: &'static str = "Infill links";
    fn settings(&self) -> String {
        if self.enclosed {
            "Sparse only · inside fill · clear of walls · up to 10 mm".into()
        } else {
            "No reduction without two walls and both skins".into()
        }
    }
    fn run(&self, (paths, geometry): &Self::Input) -> Result<Self::Output> {
        let mut out = InfillLinks::default();
        if !self.enclosed {
            return Ok(out);
        }
        let (order, lines) = &**paths;
        let (area, walls) = &**geometry;
        let end = |path, start: bool| match path {
            LocalPath::Line {
                fill: Fill::Sparse,
                index,
                reverse,
            } => Some(lines.segments[index][usize::from(reverse == start)]),
            _ => None,
        };
        for pair in order.windows(2) {
            let (Some(a), Some(b)) = (end(pair[0], false), end(pair[1], true)) else {
                continue;
            };
            if a == b {
                continue;
            }
            out.candidates += 1;
            let s = [a, b];
            if (a[0].abs_diff(b[0]) as f64).hypot(a[1].abs_diff(b[1]) as f64) > MAX_LENGTH_UM as f64 {
                out.long += 1;
            } else if !contained(area, s) {
                out.outside += 1;
            } else if !clear(walls, s) {
                out.near_wall += 1;
            } else {
                out.eligible.push(s);
            }
        }
        out.eligible.sort_unstable();
        Ok(out)
    }
    fn bytes(out: &Self::Output) -> usize {
        out.eligible.capacity() * size_of::<Segment>()
    }
}

pub(crate) fn link(
    branches: &[Branch],
    plate: &Plate,
    print: &Port<PrintPlan>,
    settings: RetractionSettings,
) -> Port<RetractionPlan> {
    let local = Port::gather(
        branches
            .iter()
            .map(|b| b.infill_links.as_ref().unwrap().all())
            .collect(),
    );
    print.zip(&local).then(Reduce {
        placements: crate::placements_um(branches, plate),
        settings,
    })
}

#[derive(Hash)]
struct Reduce {
    placements: Vec<(ObjectId, Point)>,
    settings: RetractionSettings,
}
impl Stage for Reduce {
    type Input = (
        Artifact<PrintPlan>,
        Artifact<Vec<Artifact<LayerStack<InfillLinks>>>>,
    );
    type Output = RetractionPlan;
    const NAME: &'static str = "Retraction";
    fn settings(&self) -> String {
        format!("{} · reduce within sparse fill", self.settings.settings())
    }
    fn run(&self, (plan, layers): &Self::Input) -> Result<Self::Output> {
        let lookup = self
            .placements
            .iter()
            .zip(layers.iter())
            .map(|(&(id, xy), stack)| (id, (xy, stack)))
            .collect::<BTreeMap<_, _>>();
        self.settings.plan(plan, |i| {
            let m = &plan.moves[i];
            let prev = &plan.moves[i - 1];
            let next = &plan.moves[i + 1];
            if [prev, next].iter().any(|d| {
                d.kind != MoveKind::Line(Fill::Sparse)
                    || d.object != m.object
                    || d.layer != m.layer
                    || d.to[2] != m.to[2]
            }) {
                return Ok(false);
            }
            let &([x, y], stack) = lookup.get(&m.object).ok_or("Missing infill geometry")?;
            let links = stack.get(m.layer.0).ok_or("Missing infill layer")?;
            let segment = [prev.to, m.to].map(|[a, b, _]| [a - x, b - y]);
            Ok(links.eligible.binary_search(&segment).is_ok())
        })
    }
    fn bytes(out: &Self::Output) -> usize {
        RetractionSettings::bytes(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Wall;

    #[test]
    fn exact_boundary_is_allowed_but_neither_voids_nor_rounded_excursions_are() {
        let area = vec![
            vec![[0, 0], [8000, 0], [8000, 8000], [0, 8000]],
            vec![[1000, 2000], [1000, 4000], [2000, 4000], [2000, 2000]],
            vec![[9000, 0], [10000, 0], [10000, 8000], [9000, 8000]],
        ];
        for s in [
            [[0, 0], [0, 8000]],
            [[0, 0], [8000, 0]],
            [[0, 1000], [8000, 1000]],
            [[2000, 3000], [8000, 3000]],
        ] {
            assert!(contained(&area, s));
            assert!(contained(&area, [s[1], s[0]]));
        }
        for s in [
            [[0, 3000], [8000, 3000]],    // hole away from midpoint
            [[1000, 3000], [2000, 3000]], // both ends on the same hole
            [[0, 1000], [8000, 9000]],    // diagonal through two vertices
            [[0, 1000], [8001, 1000]],    // 1 µm outside
            [[0, 5000], [9500, 5000]],    // detached island
            [[0, 1000], [5000, 6000]],    // touches a vertex
        ] {
            assert!(!contained(&area, s));
            assert!(!contained(&area, [s[1], s[0]]));
        }
    }

    #[test]
    fn wall_clearance_uses_segment_interiors_and_distinguishes_depth() {
        let mut walls = WallPaths {
            loops: vec![Wall {
                points: vec![[0, 0], [8000, 0], [8000, 8000], [0, 8000]],
                depth: 0,
                width_um: 400,
            }],
        };
        assert!(!clear(&walls, [[-1000, 4000], [9000, 4000]]));
        assert!(!clear(&walls, [[150, 1000], [150, 5000]]));
        walls.loops[0].depth = 1;
        assert!(clear(&walls, [[150, 1000], [150, 5000]]));
        assert!(!clear(&walls, [[100, 1000], [100, 5000]]));
    }
}

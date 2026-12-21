//! Avoid starting or finishing in free space when a landing extends past
//! a sparse strand. Only the optional extension is eligible for trimming.
use super::{BridgeDraft, BridgePaths, supported};
use crate::{
    BridgeLines, BridgePath, ConnectedInfill, Point, Regions, Segment, SolidPaths, WallPaths,
    geometry,
};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage};

#[derive(Hash)]
struct Contacts {
    walls: Artifact<WallPaths>,
    sparse: Artifact<ConnectedInfill>,
    solid: Artifact<SolidPaths>,
    landings: Artifact<Regions>,
    optional: Artifact<Regions>,
}

#[derive(Hash)]
struct Anchor;

pub(super) fn plan(
    proposed: &LayerPort<BridgeDraft>,
    walls: &LayerPort<WallPaths>,
    infill: &LayerPort<ConnectedInfill>,
    solid: &LayerPort<SolidPaths>,
    landings: &LayerPort<Regions>,
    optional: &LayerPort<Regions>,
) -> LayerPort<BridgePaths> {
    let below = infill
        .zip(solid)
        .window(-1..=-1, Boundary::Empty)
        .expect("previous layer");
    proposed
        .zip(&walls.zip(&below))
        .zip(&landings.zip(optional))
        .derive("Landing candidates", |(paths, areas)| {
            let (draft, local) = &**paths;
            let inputs = local
                .1
                .at(-1)
                .filter(|_| draft.islands() > 0)
                .map(|s| Contacts {
                    walls: local.0.clone(),
                    sparse: s.0.clone(),
                    solid: s.1.clone(),
                    landings: areas.0.clone(),
                    optional: areas.1.clone(),
                });
            (draft.clone(), inputs)
        })
        .map(Anchor)
}

fn delta(a: Point, b: Point) -> [f64; 2] {
    [(a[0] - b[0]) as f64, (a[1] - b[1]) as f64]
}

fn touches(p: Point, [a, b]: Segment, width: i64) -> bool {
    let [x, y] = delta(p, a);
    let [u, v] = delta(b, a);
    let t = ((x * u + y * v) / (u * u + v * v).max(1.)).clamp(0., 1.);
    (x - t * u).hypot(y - t * v) < width as f64 * 0.5
}

fn crossing([p, q]: Segment, [a, b]: Segment) -> Option<f64> {
    let [x, y] = delta(q, p);
    let [u, v] = delta(b, a);
    let [dx, dy] = delta(a, p);
    let det = x * v - y * u;
    if det == 0. {
        return None;
    }
    let t = (dx * v - dy * u) / det;
    let s = (dx * y - dy * x) / det;
    ((0.0..=1.).contains(&s) && (0.0..=1.).contains(&t)).then_some(t)
}

impl Contacts {
    fn anchored(&self, p: Point, width: i64) -> bool {
        supported(p, &self.landings)
            || self.walls.loops.iter().any(|w| {
                w.points
                    .iter()
                    .zip(w.points.iter().cycle().skip(1))
                    .any(|(&a, &b)| touches(p, [a, b], width + w.width_um))
            })
            || self.solid.paths.iter().any(|path| {
                path.points
                    .array_windows()
                    .any(|&s| touches(p, s, width + path.width_um))
            })
            || self
                .sparse
                .segments()
                .any(|s| touches(p, s, width + self.sparse.width_um))
    }

    fn trim(&self, p: Point, q: Point, width: i64) -> Result<Option<Point>> {
        if !supported(p, &self.optional) || self.anchored(p, width) {
            return Ok(None);
        }
        let mut nearest = 1.;
        for s in self.sparse.segments() {
            if let Some(t) = crossing([p, q], s)
                && t < nearest
            {
                nearest = t;
            }
        }
        let [dx, dy] = delta(q, p);
        let length = dx.hypot(dy);
        if length * (1. - nearest) < width as f64 {
            return Ok(None);
        }
        let point = [
            p[0] + (nearest * dx).round() as i64,
            p[1] + (nearest * dy).round() as i64,
        ];
        if point == p || !geometry::covers(&self.optional, [p, point])? {
            return Ok(None);
        }
        Ok(Some(point))
    }
}

impl Stage for Anchor {
    type Input = (Artifact<BridgeDraft>, Option<Contacts>);
    type Output = BridgePaths;
    const NAME: &'static str = "Land bridges";
    fn settings(&self) -> String {
        "End optional extensions on preceding sparse strands".into()
    }
    fn run(&self, (draft, contacts): &Self::Input) -> Result<BridgePaths> {
        let Some(c) = contacts else {
            return Ok(BridgePaths::default());
        };
        let proposed = draft.connect(&c.landings, |p, w| c.anchored(p, w))?;
        c.finish(proposed)
    }
    fn bytes(o: &BridgePaths) -> usize {
        o.bytes()
    }
}

impl Contacts {
    fn finish(&self, mut out: BridgePaths) -> Result<BridgePaths> {
        let draft = &out.lines;
        let mut paths = Vec::with_capacity(draft.paths.len());
        for path in &draft.paths {
            let width_um = path.width_um;
            let points = &path.points;
            let last = points.len() - 1;
            let (a, b) = (points[0], points[last]);
            let p = self.trim(a, points[1], width_um)?.unwrap_or(a);
            let q = self
                .trim(b, if last == 1 { p } else { points[last - 1] }, width_um)?
                .unwrap_or(b);
            // Never omit a chain containing any required solid fill.
            if (!self.anchored(p, width_um) || !self.anchored(q, width_um))
                && geometry::covers_path(&self.optional, points)?
            {
                out.omitted_extensions += 1;
                continue;
            }
            out.adjusted_ends += usize::from(p != a) + usize::from(q != b);
            let mut points = points.clone();
            points[0] = p;
            points[last] = q;
            paths.push(BridgePath { points, width_um });
        }
        if out.adjusted_ends > 0 || out.omitted_extensions > 0 {
            out.lines = Artifact::new(BridgeLines { paths });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Ring;
    fn rectangle(x: i64, w: i64) -> Ring {
        vec![[x, 0], [x + w, 0], [x + w, 5000], [x, 5000]]
    }
    fn data() -> Contacts {
        Contacts {
            solid: Artifact::default(),
            walls: Artifact::new(WallPaths { loops: vec![] }),
            sparse: Artifact::new(ConnectedInfill {
                turns: 0,
                width_um: 450,
                chains: vec![vec![[2000, 0], [2000, 5000]], vec![[8000, 0], [8000, 5000]]],
            }),
            landings: Artifact::new(vec![]),
            optional: Artifact::new(vec![rectangle(0, 3000), rectangle(7000, 3000)]),
        }
    }

    #[test]
    fn trims_only_inside_optional_sparse_area_and_preserves_a_solid_island() {
        let c = data();
        let a = [500, 2500];
        let b = [9500, 2500];
        assert_eq!(c.trim(a, b, 400).unwrap(), Some([2000, 2500]));
        assert_eq!(c.trim(b, a, 400).unwrap(), Some([8000, 2500]));
        assert!(!geometry::covers(&c.optional, [a, b]).unwrap());
        let mut hole = rectangle(1200, 100);
        for p in &mut hole {
            p[1] = 1000 + p[1] / 2;
        }
        hole.reverse();
        let protected = Contacts {
            optional: Artifact::new(vec![rectangle(0, 3000), hole]),
            ..c
        };
        assert_eq!(protected.trim(a, b, 400).unwrap(), None);
        assert!(
            protected
                .trim([500, 3700], [9500, 3700], 400)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_loose_row_can_only_be_omitted_in_the_optional_extension() {
        let draft = BridgePaths {
            lines: Artifact::new(BridgeLines {
                paths: vec![
                    [[100, 1000], [1300, 1000]],
                    [[2600, 1500], [4200, 1500]],
                    [[500, 2500], [9500, 2500]],
                ]
                .into_iter()
                .map(|s| BridgePath {
                    points: s.to_vec(),
                    width_um: 400,
                })
                .collect(),
            }),
            directions: vec![],
            without_two_landings: 3,
            adjusted_ends: 0,
            omitted_extensions: 0,
        };
        let result = data().finish(draft).unwrap();
        assert_eq!(result.omitted_extensions, 1);
        assert_eq!(result.adjusted_ends, 2);
        assert_eq!(
            result.lines.segments().map(|(s, _)| s).collect::<Vec<_>>(),
            vec![[[2600, 1500], [4200, 1500]], [[2000, 2500], [8000, 2500]]]
        );
    }
}

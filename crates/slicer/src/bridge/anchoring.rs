// SPDX-License-Identifier: AGPL-3.0-only
//! Avoid starting or finishing in free space when a landing extends past
//! a sparse strand. Only the optional extension is eligible for trimming.
use super::{BridgeDraft, BridgePaths, supported};
use crate::{
    BridgeLines, BridgePath, ConnectedInfill, Point, Regions, Segment, SolidPaths, WallPaths,
    geometry,
};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage};

#[derive(Clone, Hash)]
struct Contacts {
    bridges: Artifact<BridgeLines>,
    walls: Artifact<WallPaths>,
    sparse: Artifact<ConnectedInfill>,
    solid: Artifact<SolidPaths>,
    landings: Artifact<Regions>,
    optional: Artifact<Regions>,
}

#[derive(Hash)]
struct Landing {
    draft: Artifact<BridgeDraft>,
    contacts: Option<Contacts>,
    needed_above: bool,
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
    let above = proposed.window(1..=1, Boundary::Empty).unwrap();
    proposed
        .zip(&walls.zip(&below))
        .zip(&landings.zip(optional))
        .zip(&above)
        .derive("Landing candidates", |(current, above)| {
            let (paths, areas) = &**current;
            let (draft, local) = &**paths;
            let inputs = local
                .1
                .at(-1)
                .filter(|_| draft.islands() > 0)
                .map(|s| Contacts {
                    bridges: Artifact::default(),
                    walls: local.0.clone(),
                    sparse: s.0.clone(),
                    solid: s.1.clone(),
                    landings: areas.0.clone(),
                    optional: areas.1.clone(),
                });
            Landing {
                draft: draft.clone(),
                needed_above: inputs.is_some() && above.at(1).is_some_and(|d| d.islands() > 0),
                contacts: inputs,
            }
        })
        .scan(Artifact::default(), Anchor, |a| &a.next_bank)
}

fn delta(a: Point, b: Point) -> [f64; 2] {
    [(a[0] - b[0]) as f64, (a[1] - b[1]) as f64]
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

/// A turn may land on the side of a perimeter already printed on this
/// layer. The independent audit later checks the actual seamed edges.
pub(super) fn meets_wall(walls: &WallPaths, p: Point, width: i64) -> bool {
    walls.loops.iter().any(|wall| {
        geometry::edges(&wall.points)
            .any(|s| geometry::point_in_capsule(p, s, width + wall.width_um))
    })
}

impl Contacts {
    fn anchored(&self, p: Point, width: i64) -> bool {
        supported(p, &self.landings)
            || meets_wall(&self.walls, p, width)
            || self
                .bridges
                .segments()
                .any(|(s, w)| geometry::point_in_capsule(p, s, width + w))
            || self.solid.paths.iter().any(|path| {
                path.segments()
                    .any(|(s, w)| geometry::point_in_capsule(p, s, width + w))
            })
            || self
                .sparse
                .segments()
                .any(|s| geometry::point_in_capsule(p, s, width + self.sparse.width_um))
    }

    fn trim(&self, p: Point, q: Point, width: i64) -> Result<Option<Point>> {
        if !supported(p, &self.optional) || self.anchored(p, width) {
            return Ok(None);
        }
        let Some((nearest, bank, bank_width)) = self
            .sparse
            .segments()
            .map(|s| (s, self.sparse.width_um))
            .chain(self.bridges.segments())
            .filter_map(|(s, w)| crossing([p, q], s).map(|t| (t, s, w)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
        else {
            return Ok(None);
        };
        let [dx, dy] = delta(q, p);
        let length = dx.hypot(dy);
        if length * (1. - nearest) < width as f64 {
            return Ok(None);
        }
        let at = |t: f64| {
            [
                p[0] + (t * dx).round() as i64,
                p[1] + (t * dy).round() as i64,
            ]
        };
        let point = at(nearest);
        if point == p || !geometry::covers(&self.optional, [p, point])? {
            return Ok(None);
        }
        // Studio v02.09.02.62, PrintObject.cpp::construct_anchored_polygon
        // extends each span one width past its anchor. Row fitting can move
        // a free end off that anchor. At the replacement crossing, retain
        // one fitted width only when the cap centre stays inside the same
        // deposited strand. Across a steep or narrow bank stop at its axis.
        let overrun = width as f64 / length;
        if nearest > overrun {
            let tip = at(nearest - overrun);
            if tip != p
                && geometry::point_in_capsule(tip, bank, bank_width)
                && geometry::covers(&self.optional, [p, tip])?
            {
                return Ok(Some(tip));
            }
        }
        Ok(Some(point))
    }
}

impl Stage for Anchor {
    type Input = (Artifact<Landing>, Artifact<BridgeLines>);
    type Output = BridgePaths;
    const NAME: &'static str = "Land bridges";
    const VERSION: u32 = 8;
    fn settings(&self) -> String {
        "Land on prior tracks · retain one width over supported crossings".into()
    }
    fn run(&self, (layer, previous): &Self::Input) -> Result<BridgePaths> {
        let Some(base) = &layer.contacts else {
            return Ok(BridgePaths::default());
        };
        let c = Contacts {
            bridges: previous.clone(),
            ..base.clone()
        };
        let proposed = layer
            .draft
            .connect(&c.landings, 0, |p, w| c.anchored(p, w))?;
        let mut out = c.finish(proposed)?;
        if layer.needed_above {
            out.next_bank = out.lines.clone();
        }
        Ok(out)
    }
    fn bytes(o: &BridgePaths) -> usize {
        o.bytes()
    }
}

impl Contacts {
    fn finish(&self, mut out: BridgePaths) -> Result<BridgePaths> {
        let draft = &out.lines;
        let mut paths = Vec::with_capacity(draft.paths.len());
        let mut fits = Vec::with_capacity(draft.paths.len());
        for (index, path) in draft.paths.iter().enumerate() {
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
            fits.push(out.fits[index]);
        }
        if out.adjusted_ends > 0 || out.omitted_extensions > 0 {
            out.lines = Artifact::new(BridgeLines { paths });
            out.fits = Artifact::new(fits);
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
            bridges: Artifact::default(),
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

    // Four strokes cross a rectangular gap. The second row misses the
    // left bank at the inner inset. The next supported turn on the right
    // must keep its original sweep regardless of the resulting split.
    fn four_rows(bank_x: i64) -> (Contacts, BridgePaths) {
        use super::super::{BridgeDirection, BridgeSurface, SpanLines};
        use crate::bead::Line;

        let area = Artifact::new(vec![vec![[0, 0], [8000, 0], [8000, 1801], [0, 1801]]]);
        let surface = BridgeSurface {
            detail: None,
            area: area.clone(),
            direction: BridgeDirection(0),
            reverse_sweep: false,
        };
        let draft = SpanLines(Line {
            width_um: 400,
            pitch_um: 450,
        })
        .run(&(Artifact::new(vec![surface]), area))
        .unwrap();
        assert_eq!(draft.lines(), 4);
        let mut c = data();
        c.sparse = Artifact::new(ConnectedInfill {
            turns: 0,
            width_um: 450,
            chains: vec![
                vec![[bank_x, 0], [bank_x, 900]],
                vec![[0, 225], [1000, 225]],
                vec![[0, 1125], [0, 1800]],
                vec![[8000, 0], [8000, 1800]],
            ],
        });
        c.optional = Artifact::new(vec![rectangle(0, 3000)]);
        let layer = Landing {
            draft: Artifact::new(draft),
            contacts: Some(c.clone()),
            needed_above: true,
        };
        let out = Anchor
            .run(&(Artifact::new(layer), Artifact::default()))
            .unwrap();
        assert_eq!(out.lines.fingerprint(), out.next_bank.fingerprint());
        assert!(
            out.lines
                .segments()
                .all(|(s, w)| s.iter().all(|&p| c.anchored(p, w)))
        );
        (c, out)
    }

    #[test]
    fn splitting_a_turn_keeps_the_next_bank_and_lands_both_exposed_ends() {
        let (c, out) = four_rows(1200);
        assert!(!c.anchored([224, 675], 400));
        assert!(!c.anchored([23, 675], 400));
        assert_eq!(out.split_turns, 1);
        assert_eq!(out.adjusted_ends, 1);
        assert_eq!(out.lines.paths.len(), 2);
        let next = &out.lines.paths[1].points;
        assert_eq!(next[0][0], 1200);
        // Rows two and three still share the right-hand return.
        assert_eq!([next[1][0], next[2][0]], [7776, 7776]);
    }

    #[test]
    fn supported_turns_and_supported_free_anchors_need_no_trimming() {
        let (_, joined) = four_rows(0);
        assert_eq!(joined.split_turns, 0);
        assert_eq!(joined.lines.paths.len(), 1);
        assert_eq!(joined.adjusted_ends, 0);

        let (c, split) = four_rows(-220);
        assert!(!c.anchored([224, 675], 400));
        assert!(c.anchored([23, 675], 400));
        assert_eq!(split.split_turns, 1);
        assert_eq!(split.adjusted_ends, 0);
        assert_eq!(split.lines.paths.len(), 2);
        assert_eq!(split.lines.paths[0].points.last().unwrap()[0], 23);
        assert_eq!(split.lines.paths[1].points[0][0], 23);
    }

    #[test]
    fn a_turn_at_tangency_splits_and_both_new_ends_still_land() {
        // The second row turns at x=224. The 400 µm bridge and 450 µm
        // support need strictly less than 425 µm between their axes.
        for (distance, splits) in [(424, 0), (425, 1), (426, 1)] {
            let (c, out) = four_rows(224 - distance);
            assert_eq!(out.split_turns, splits);
            assert_eq!(out.lines.paths.len(), 1 + splits);
            assert_eq!(out.adjusted_ends, 0);
            assert_eq!(out.omitted_extensions, 0);
            // Independent integer check for this fixture's finite,
            // axis-aligned tracks. Include the intermediate corners.
            for (segment, width) in out.lines.segments() {
                assert_eq!(width, 400);
                for p in segment {
                    let supported = c.sparse.segments().any(|[a, b]| {
                        let gap = |i: usize| p[i] - p[i].clamp(a[i].min(b[i]), a[i].max(b[i]));
                        gap(0).pow(2) + gap(1).pow(2) < 425_i64.pow(2)
                    });
                    assert!(supported, "unanchored {p:?} at {distance} µm");
                }
            }
        }
    }

    #[test]
    fn wall_landings_need_positive_disk_overlap_even_at_a_corner() {
        let walls = WallPaths {
            loops: vec![crate::Wall {
                width_um: 420,
                depth: 0,
                points: rectangle(0, 2000),
            }],
        };
        // At the outer side the centre can be in air by almost half
        // a bridge width. Mere tangency is not load-bearing.
        assert!(meets_wall(&walls, [-409, 2500], 400));
        assert!(!meets_wall(&walls, [-410, 2500], 400));
        assert!(!meets_wall(&walls, [-300, -300], 400));
        assert!(meets_wall(&walls, [-280, -280], 400));
    }

    #[test]
    fn only_a_real_previous_track_can_support_or_clip_an_optional_tip() {
        let mut c = data();
        let p = [500, 2500];
        let q = [9500, 2500];
        assert!(!c.anchored(p, 400));
        c.bridges = Artifact::new(BridgeLines {
            paths: vec![BridgePath {
                points: vec![[1000, 2200], [1000, 2800]],
                width_um: 400,
            }],
        });
        assert!(c.anchored([601, 2500], 400));
        assert!(!c.anchored([600, 2500], 400));
        assert_eq!(c.trim(p, q, 400).unwrap(), Some([1000, 2500]));
        c.optional = Artifact::default();
        assert_eq!(c.trim(p, q, 400).unwrap(), None);
        c.bridges = Artifact::default();
        assert!(!c.anchored([601, 2500], 400));
    }

    #[test]
    fn shallow_sparse_crossings_keep_a_fitted_width_in_either_direction() {
        let mut c = data();
        c.sparse = Artifact::new(ConnectedInfill {
            turns: 0,
            width_um: 450,
            chains: vec![
                vec![[0, 1500], [4000, 3500]],
                vec![[10000, 1500], [6000, 3500]],
            ],
        });
        let (a, b) = ([500, 2500], [9500, 2500]);
        // The crossings are at 2000 and 8000. Both 420 µm overruns keep
        // their centres inside the lower strands (distance 188 < 225).
        assert_eq!(c.trim(a, b, 420).unwrap(), Some([1580, 2500]));
        assert_eq!(c.trim(b, a, 420).unwrap(), Some([8420, 2500]));
        let mut hole = rectangle(1000, 100);
        for p in &mut hole {
            p[1] = 1000 + p[1] / 2;
        }
        hole.reverse();
        c.optional = Artifact::new(vec![rectangle(0, 3000), hole]);
        assert_eq!(c.trim(a, b, 420).unwrap(), None);
    }

    #[test]
    fn a_previous_bridge_uses_its_deposited_width_and_crossing_angle() {
        let landing = |bank: Segment, width_um| {
            let mut c = data();
            c.sparse = Artifact::new(ConnectedInfill {
                turns: 0,
                width_um: 450,
                chains: vec![],
            });
            c.bridges = Artifact::new(BridgeLines {
                paths: vec![BridgePath {
                    points: bank.to_vec(),
                    width_um,
                }],
            });
            c.trim([500, 2500], [9500, 2500], 400).unwrap()
        };
        let shallow = [[0, 1500], [4000, 3500]];
        // At x=1600 the proposed cap centre is 179 µm from the crossing
        // strand. A 350 µm bridge has a radius of 175, even at 400 pitch.
        assert_eq!(landing(shallow, 350), Some([2000, 2500]));
        assert_eq!(landing(shallow, 400), Some([1600, 2500]));
        // A 3:4 bank puts the cap centre exactly on the 240 µm boundary.
        // Tangency and a perpendicular approach both stop at the crossing.
        let tangent = [[0, 1000], [4000, 4000]];
        for bank in [tangent, [tangent[1], tangent[0]]] {
            assert_eq!(landing(bank, 479), Some([2000, 2500]));
            assert_eq!(landing(bank, 480), Some([2000, 2500]));
            assert_eq!(landing(bank, 481), Some([1600, 2500]));
        }
        let steep = [[2000, 0], [2000, 5000]];
        assert_eq!(landing(steep, 480), Some([2000, 2500]));
    }

    #[test]
    fn an_unrelated_nearby_strand_cannot_extend_the_crossing() {
        let mut c = data();
        c.sparse = Artifact::new(ConnectedInfill {
            turns: 0,
            width_um: 450,
            chains: vec![
                vec![[2000, 0], [2000, 5000]],
                vec![[1300, 2501], [1700, 2501]],
            ],
        });
        assert!(c.anchored([1600, 2500], 400));
        assert_eq!(
            c.trim([500, 2500], [9500, 2500], 400).unwrap(),
            Some([2000, 2500])
        );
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
        assert!(protected.trim([500, 3700], [9500, 3700], 400).unwrap().is_some());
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
            fits: Artifact::new(
                (0..3)
                    .map(|i| super::super::BridgeFit {
                        width_nm: 400_000 + i * 10,
                        nominal: Default::default(),
                        segments: 1,
                    })
                    .collect(),
            ),
            directions: vec![],
            without_two_landings: 3,
            split_turns: 0,
            adjusted_ends: 0,
            omitted_extensions: 0,
            next_bank: Artifact::default(),
        };
        let result = data().finish(draft).unwrap();
        assert_eq!(result.omitted_extensions, 1);
        assert_eq!(
            result.fits.iter().map(|f| f.width_nm).collect::<Vec<_>>(),
            [400_010, 400_020]
        );
        assert_eq!(result.adjusted_ends, 2);
        assert_eq!(
            result.lines.segments().map(|(s, _)| s).collect::<Vec<_>>(),
            vec![[[2600, 1500], [4200, 1500]], [[2000, 2500], [8000, 2500]]]
        );
    }
}

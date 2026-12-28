// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, SeamPlacer.cpp,
//! PerimeterDistancer, calculate_overhangs_and_layer_embedding,
//! SeamComparator and pick_seam_point.
use super::{Candidate, Candidates, Visibility, candidates::Generate};
use crate::{
    Point,
    geometry::{self, FinePolygons, FineRegions},
};
use pipeline::{Artifact, Result, Stage, Window};
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use std::ops::Range;

fn gauss(x: f32, falloff: f32) -> f32 {
    ((1. / (falloff * x * x + 1.)).exp() - 1.) / (std::f32::consts::E - 1.)
}

impl Candidate {
    pub fn angle_penalty(&self) -> f32 {
        gauss(self.angle_rad, 3.) + 1. / (2. + (-self.angle_rad).exp())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Score {
    pub visibility: f32,
    /// Signed distance to the current material boundary, negative inside.
    /// Diagnostic only. Studio enables embedding at multi-region joins.
    pub outline_distance_mm: f32,
    pub overhang_mm: f32,
    pub overhang_degree: f32,
    pub extra_overhang: f32,
    pub penalty: f32,
}

impl Hash for Score {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let Self {
            visibility,
            outline_distance_mm,
            overhang_mm,
            overhang_degree,
            extra_overhang,
            penalty,
        } = *self;
        [visibility, outline_distance_mm, overhang_mm].map(super::bits).hash(state);
        [overhang_degree, extra_overhang, penalty].map(super::bits).hash(state);
    }
}

impl Score {
    /// Lower is better. Even *equal* positive overhangs end Studio's
    /// comparison, so preserve the first candidate in iteration order.
    pub fn compare(&self, other: &Self) -> Ordering {
        if self.overhang_mm > 0. || other.overhang_mm > 0. {
            self.overhang_mm.total_cmp(&other.overhang_mm)
        } else {
            self.penalty.total_cmp(&other.penalty)
        }
    }

    /// May this proposal replace the current seam during alignment?
    /// The flow width belongs to the proposal, not the incumbent.
    pub fn not_much_worse(&self, other: &Self, width_mm: f32) -> bool {
        if (self.overhang_mm - other.overhang_mm).abs() > 0.1 * width_mm {
            return self.overhang_mm < other.overhang_mm;
        }
        self.penalty - other.penalty < 0.3
    }
}

#[derive(Hash)]
pub struct Scores {
    /// Shared with the candidate stage. Indices below address its two arrays.
    pub candidates: Artifact<Candidates>,
    slice_z_bits: u32,
    height_um: u64,
    pub points: Vec<Score>,
    /// Global point index of each perimeter's initial winner.
    pub winners: Vec<usize>,
}

impl Scores {
    pub fn slice_z_mm(&self) -> f32 {
        f32::from_bits(self.slice_z_bits)
    }
    pub fn height_mm(&self) -> f32 {
        self.height_um as f32 / 1000.
    }
    pub fn position_mm(&self, index: usize) -> [f32; 3] {
        let [x, y] = self.candidates.points[index].xy_mm;
        [x, y, self.slice_z_mm()]
    }
    pub fn not_much_worse(&self, proposal: usize, incumbent: usize) -> bool {
        let perimeter = self.candidates.points[proposal].perimeter;
        let width = self.candidates.perimeters[perimeter].width_mm();
        self.points[proposal].not_much_worse(&self.points[incumbent], width)
    }
}

#[derive(Hash)]
pub(super) struct Evaluate {
    pub frame: crate::stages::SectionFrame,
    pub z_offset_bits: u32,
    pub away_from_overhangs: bool,
}

type Geometry = (Artifact<Candidates>, Artifact<Window<FineRegions>>);
type Slice = (Artifact<Geometry>, Artifact<Range<u64>>);

impl Stage for Evaluate {
    type Input = (Artifact<Slice>, Artifact<Visibility>);
    type Output = Scores;
    const NAME: &'static str = "Seam scores";
    const VERSION: u32 = 4;

    fn settings(&self) -> String {
        if self.away_from_overhangs {
            "Aligned · extend overhangs 1 mm"
        } else {
            "Aligned · local overhangs"
        }
        .into()
    }

    fn run(&self, (slice, visibility): &Self::Input) -> Result<Scores> {
        let (geometry, span) = &**slice;
        let (candidates, regions) = &**geometry;
        let height_um = span.end - span.start;
        let height = height_um as f64 / 1000.;
        let slice_z = (span.start as f64 + height_um as f64 * 0.5) as f32 / 1000.;
        let local_z = slice_z - f32::from_bits(self.z_offset_bits);
        if !local_z.is_finite() {
            return Err("Invalid mesh Z offset for seam visibility".into());
        }
        let current = Outline::new(regions.at(0).expect("current layer"));
        let previous = regions.at(-1).map(|r| Outline::new(r));
        let mut points = Vec::with_capacity(candidates.points.len());
        let mut winners = Vec::with_capacity(candidates.perimeters.len());
        for perimeter in &candidates.perimeters {
            let width = perimeter.width_mm();
            let range = perimeter.range.clone();
            let samples = &candidates.points[range.clone()];
            for sample in samples {
                // The ray samples live in source space. Support outlines and
                // targets stay on the same local grid as the candidates.
                let [x, y] = self.frame.source_mm(sample.xy_mm);
                let mut score = Score {
                    visibility: visibility.at_source([x, y, f64::from(local_z)]),
                    outline_distance_mm: current.distance(sample.xy_mm),
                    ..Score::default()
                };
                if let Some(lower) = &previous {
                    // The 45° overhang threshold permits a lateral shift of
                    // one layer height. An empty lower layer gives no support.
                    let d = f64::from(lower.distance(sample.xy_mm)) + f64::from(0.6 * width);
                    score.overhang_mm = (d - height).max(0.) as f32;
                    score.overhang_degree = ((d / f64::from(width)) as f32).clamp(0., f32::MAX);
                }
                points.push(score);
            }
            if self.away_from_overhangs {
                spread_overhangs(samples, &mut points[range.clone()]);
            }
            let mut winner = range.start;
            for i in range {
                let s = &mut points[i];
                s.penalty = (s.overhang_mm
                    + s.visibility
                    + 0.6 * candidates.points[i].angle_penalty()
                    + s.extra_overhang)
                    .min(f32::MAX);
                if points[i].compare(&points[winner]).is_lt() {
                    winner = i;
                }
            }
            winners.push(winner);
        }
        Ok(Scores {
            candidates: candidates.clone(),
            slice_z_bits: slice_z.to_bits(),
            height_um,
            points,
            winners,
        })
    }

    fn bytes(out: &Scores) -> usize {
        size_of::<Scores>()
            + out.points.capacity() * size_of::<Score>()
            + out.winners.capacity() * size_of::<usize>()
            + Generate::bytes(&out.candidates)
    }
}

// As in Studio, a source sets its own value before spreading to either
// side. Earlier neighbours can be overwritten when they become sources.
fn spread_overhangs(samples: &[Candidate], scores: &mut [Score]) {
    let n = scores.len();
    for i in 0..n {
        let degree = scores[i].overhang_degree;
        if degree <= 0. {
            continue;
        }
        scores[i].extra_overhang = degree;
        for step in [n - 1, 1] {
            let mut distance = 0.;
            let mut prev = i;
            for _ in 1..n {
                let next = (prev + step) % n;
                let [x, y] = samples[prev].xy_mm;
                let [u, v] = samples[next].xy_mm;
                distance += (x - u).hypot(y - v);
                if distance > 1. {
                    break;
                }
                let s = &mut scores[next];
                s.extra_overhang = s.extra_overhang.max(degree * gauss(distance, 10.));
                prev = next;
            }
        }
    }
}

struct Outline(Vec<[[f64; 2]; 2]>);

impl Outline {
    fn new(section: &FineRegions) -> Self {
        let mut edges = Vec::new();
        let units_per_mm = 1000. * FinePolygons::UNITS_PER_UM as f64;
        for ring in section.working_rings().iter().filter(|r| r.len() >= 3) {
            let clean = clean_ring(ring);
            edges.extend(
                geometry::edges(&clean)
                    .map(|edge| edge.map(|p| p.map(|x| x as f64 / units_per_mm))),
            );
        }
        Self(edges)
    }

    // PerimeterDistancer signs the distance using the nearest oriented
    // segment. The section has CCW exteriors and clockwise holes.
    fn distance(&self, xy: [f32; 2]) -> f32 {
        let p @ [x, y] = xy.map(f64::from);
        let mut best = f64::INFINITY;
        let mut inside = false;
        let mut ambiguous = false;
        for &[a, b] in &self.0 {
            let d = geometry::distance2(p, a, b);
            if d <= best {
                let left = (b[0] - a[0]) * (y - a[1]) > (b[1] - a[1]) * (x - a[0]);
                ambiguous = d == best && (ambiguous || left != inside);
                best = d;
                inside = left;
            }
        }
        if ambiguous {
            // Rays beyond an acute corner can be on opposite sides of
            // two equally close segments. Resolve using material parity
            // so that a different ring opening cannot flip the sign.
            inside = self.0.iter().fold(false, |odd, &[a, b]| {
                odd ^ ((a[1] > y) != (b[1] > y)
                    && x < a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]))
            });
        }
        let distance = (best.sqrt() as f32).min(f32::MAX);
        if inside { -distance } else { distance }
    }
}

// Studio removes near duplicates and spike tips within 0.001 mm from
// the distance query only. Fall back to the original if it collapses.
fn clean_ring(input: &[Point]) -> Vec<Point> {
    let close = |a: Point, b: Point| {
        let dx = a[0].abs_diff(b[0]);
        let dy = a[1].abs_diff(b[1]);
        let unit = FinePolygons::UNITS_PER_UM as u64;
        dx <= unit && dy <= unit && dx * dx + dy * dy <= unit * unit
    };
    let mut ring = input.to_vec();
    loop {
        let n = ring.len();
        let keep = |&i: &usize| {
            let prev = ring[(i + n - 1) % n];
            !close(prev, ring[i]) && !close(prev, ring[(i + 1) % n])
        };
        if (0..n).all(|i| keep(&i)) {
            return ring;
        }
        ring = (0..n).filter(keep).map(|i| ring[i]).collect();
        if ring.len() < 3 {
            return input.to_vec();
        }
    }
}

#[test]
fn acute_tip_does_not_hide_an_unsupported_query_on_a_distance_tie() {
    let mut ring = vec![[0, 0], [1000, -125], [1000, 125]];
    for _ in 0..3 {
        let outline = Outline::new(&FineRegions::from_regions(std::slice::from_ref(&ring)));
        assert_eq!(outline.distance([-0.125, 0.125]), 0.125_f32.hypot(0.125));
        assert!(outline.distance([0.75, 0.]) < 0.);
        ring.rotate_left(1);
    }
}

#[test]
fn spike_cleanup_does_not_change_wall_or_erase_a_tiny_ring() {
    let ring = vec![
        [0, 0],
        [1000, 0],
        [1000, 1000],
        [500, 1000],
        [500, 300],
        [501, 1000],
        [0, 1000],
    ];
    let outline = Outline::new(&FineRegions::from_regions(&[ring]));
    assert_eq!(outline.distance([0.5, 0.5]), -0.5);
    let tiny = [[0, 0], [1, 0], [0, 1]];
    assert_eq!(clean_ring(&tiny), tiny);
}

#[test]
fn overhang_penalty_spreads_both_ways_around_the_closing_edge() {
    let samples = [[0., 0.], [0.5, 0.], [2., 0.], [2., 0.5], [0., 0.5]].map(|xy_mm| Candidate {
        perimeter: 0,
        xy_mm,
        angle_rad: 0.,
        midpoint: false,
    });
    let mut scores = [Score::default(); 5];
    scores[0].overhang_degree = 2.;
    spread_overhangs(&samples, &mut scores);
    assert_eq!(
        scores.map(|s| s.extra_overhang),
        [2., 2. * gauss(0.5, 10.), 0., 0., 2. * gauss(0.5, 10.)]
    );
}

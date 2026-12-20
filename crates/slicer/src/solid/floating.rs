// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Studio v02.09.02.62, FillFloatingConcentric.cpp.
//! Split an ordered stroke at sparse-area crossings, then merge short
//! transitions. Sparse strands guide seam choice, not fill ownership.
use super::{SolidPath, SolidPaths};
use crate::{
    ConnectedInfill, Point, Regions,
    geometry::{self, Insets},
};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage, Window};

#[derive(Hash)]
struct Seams {
    nozzle_um: u32,
}
type Support = (Artifact<Regions>, Artifact<ConnectedInfill>);

pub(super) fn seams(
    paths: &LayerPort<SolidPaths>,
    previous: &LayerPort<Window<Regions>>,
    connected: &LayerPort<ConnectedInfill>,
    nozzle_um: u32,
) -> LayerPort<SolidPaths> {
    let below = connected.window(-1..=-1, Boundary::Empty).unwrap();
    paths
        .zip(&previous.zip(&below))
        .derive("Loop support", |(paths, below)| {
            let support = if paths.paths.iter().any(|p| p.vertical && p.from_loop) {
                below.0.at(-1).cloned().zip(below.1.at(-1).cloned())
            } else {
                None
            };
            (paths.clone(), support)
        })
        .map(Seams { nozzle_um })
}

impl Stage for Seams {
    type Input = (Artifact<SolidPaths>, Option<Support>);
    type Output = SolidPaths;
    const NAME: &'static str = "Shell seams";
    fn settings(&self) -> String {
        format!(
            "Prefer supported starts · {:.3} mm seam gap",
            self.nozzle_um as f64 * 0.00015
        )
    }
    fn run(&self, (base, support): &Self::Input) -> Result<SolidPaths> {
        let mut out = (**base).clone();
        let lower = match support {
            Some((area, _)) => Insets::new(area).at(1)?,
            None => vec![],
        };
        let mut last = [0, 0];
        for path in &mut out.paths {
            let closed = path.from_loop;
            if closed {
                path.points.pop();
                let start = path
                    .points
                    .iter()
                    .enumerate()
                    .min_by_key(|&(_, &p)| {
                        let free = path.vertical
                            && lower.iter().filter(|r| geometry::contains(r, p)).count() % 2 == 1
                            && !support.as_ref().is_some_and(|(_, lines)| {
                                lines
                                    .segments()
                                    .any(|s| geometry::closer_than([p, p], s, lines.width_um / 2))
                            });
                        (free, dist(last, p).round() as i64)
                    })
                    .unwrap()
                    .0;
                path.points.rotate_left(start);
                path.points.push(path.points[0]);
            }
            if closed {
                trim(path, f64::from(self.nozzle_um) * 0.15);
            }
            last = *path.points.last().unwrap();
        }
        out.paths.retain(|p| p.points.len() > 1);
        Ok(out)
    }
    fn bytes(out: &SolidPaths) -> usize {
        out.bytes()
    }
}

// A repeated closing point triggers Studio's edge-intersection guard.
// Preserve the vertical shell rate for these loops. Open paths may split
// into separate speed runs without changing their endpoints or order.
pub(super) fn mark(
    paths: &LayerPort<SolidPaths>,
    previous: &LayerPort<Window<Regions>>,
) -> LayerPort<SolidPaths> {
    paths
        .zip(previous)
        .derive("Floating candidates", |(paths, previous)| {
            let lower = if paths.paths.iter().any(|p| p.vertical && !p.from_loop) {
                previous.at(-1).cloned()
            } else {
                None
            };
            (paths.clone(), lower)
        })
        .map(Mark)
}

#[derive(Hash)]
struct Mark;
impl Stage for Mark {
    type Input = (Artifact<SolidPaths>, Option<Artifact<Regions>>);
    type Output = SolidPaths;
    const NAME: &'static str = "Floating shells";
    fn settings(&self) -> String {
        "Split over sparse fill · 2 mm minimum run and gap".into()
    }
    fn run(&self, (base, support): &Self::Input) -> Result<SolidPaths> {
        let mut out = (**base).clone();
        if let Some(area) = support {
            let lower = Insets::new(area).at(1)?;
            for path in &mut out.paths {
                if path.vertical && !path.from_loop && !lower.is_empty() {
                    split(path, &lower)?;
                }
            }
        }
        Ok(out)
    }
    fn bytes(out: &SolidPaths) -> usize {
        out.bytes()
    }
}

fn dist(a: Point, b: Point) -> f64 {
    ((a[0] - b[0]) as f64).hypot((a[1] - b[1]) as f64)
}

fn split(path: &mut SolidPath, lower: &Regions) -> Result<()> {
    let source = std::mem::take(&mut path.points);
    path.floating.clear();
    path.points.push(source[0]);
    let mut vertices = Vec::with_capacity(source.len() - 1);
    let mut push = |p, flag| {
        if path.points.last() != Some(&p) {
            path.points.push(p);
            path.floating.push(flag);
        }
        path.points.len() - 1
    };
    for &[a, b] in source.array_windows() {
        let mut spans = geometry::inside(lower, [a, b])?;
        // Clipper returns unoriented fragments. Walk them in chain order.
        for span in &mut spans {
            if dist(a, span[0]) > dist(a, span[1]) {
                span.swap(0, 1);
            }
        }
        spans.sort_by(|s, t| dist(a, s[0]).total_cmp(&dist(a, t[0])));
        for [start, end] in spans {
            push(start, false);
            push(end, true);
        }
        vertices.push(push(b, false));
    }
    // Merge supported gaps shorter than 2 mm, then remove floating
    // runs shorter than 2 mm, in that order.
    for value in [false, true] {
        let mut i = 0;
        while i < path.floating.len() {
            let start = i;
            let flag = path.floating[i];
            let mut length = 0.;
            while i < path.floating.len() && path.floating[i] == flag {
                length += dist(path.points[i], path.points[i + 1]);
                i += 1;
            }
            if flag == value && length < 2000. && (value || (start != 0 && i < path.floating.len()))
            {
                path.floating[start..i].fill(!value);
            }
        }
    }
    // Discard temporary intersections after smoothing, keeping every
    // original vertex even when consecutive edges run at the same rate.
    let mut vertices = vertices.into_iter().peekable();
    let mut kept = 0;
    for end in 1..path.points.len() {
        let original = vertices.next_if_eq(&end).is_some();
        if original || path.floating.get(end) != Some(&path.floating[end - 1]) {
            path.points[kept + 1] = path.points[end];
            path.floating[kept] = path.floating[end - 1];
            kept += 1;
        }
    }
    path.points.truncate(kept + 1);
    path.floating.truncate(kept);
    Ok(())
}

fn trim(path: &mut SolidPath, mut amount: f64) {
    while path.points.len() > 1 && amount > 0. {
        let n = path.points.len();
        let (a, b) = (path.points[n - 2], path.points[n - 1]);
        let length = dist(a, b);
        if length > amount {
            let p = std::array::from_fn(|i| {
                b[i] + ((a[i] - b[i]) as f64 * amount / length).round() as i64
            });
            if p != a {
                path.points[n - 1] = p;
                break;
            }
        }
        path.points.pop();
        path.floating.pop();
        amount -= length;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_gaps_merge_before_short_free_runs_are_removed_in_both_directions() {
        let band = |x, y| vec![[x, -500], [y, -500], [y, 500], [x, 500]];
        let lower = vec![band(1000, 2500), band(3200, 4600), band(7000, 8100)];
        for reverse in [false, true] {
            let mut points = vec![[0, 0], [9000, 0]];
            if reverse {
                points.reverse();
            }
            let mut p = SolidPath {
                points,
                width_um: 420,
                pass: 0,
                vertical: true,
                from_loop: false,
                floating: vec![false],
            };
            split(&mut p, &lower).unwrap();
            if reverse {
                p.points.reverse();
                p.floating.reverse();
            }
            assert_eq!(
                p.points.iter().map(|p| p[0]).collect::<Vec<_>>(),
                [0, 1000, 4600, 9000]
            );
            assert_eq!(p.floating, [false, true, false]);
        }
    }
}

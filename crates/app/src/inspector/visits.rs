//! Top view of the walls of one object on a layer, in the order of the print. It omits wipes and
//! lifts.
use crate::widgets::*;
use gpui::{PathBuilder, canvas, point, prelude::*, px, rgb};
use slicer::{LayerId, MoveKind, Point, PrintPlan, Segment};

const GAP: u32 = 0xffbd70;
const START: u32 = 0x65d79c;

/// The moves of an object on a layer.
#[derive(Default)]
pub(super) struct Visit {
    /// How many of them put material down, and how far they go.
    pub lines: usize,
    pub line_mm: f64,
    walls: Vec<Segment>,
    /// From the end of a wall to the start of the next one.
    gaps: Vec<Segment>,
    starts: Vec<Point>,
}

fn length_mm([[x, y], [u, v]]: Segment) -> f64 {
    ((x - u) as f64).hypot((y - v) as f64) / 1000.
}

impl Visit {
    pub fn new(plan: &PrintPlan, object: mesh::ObjectId, layer: LayerId) -> Option<Self> {
        let own = |run: &&slicer::LayerRun| {
            run.layer == layer && plan.moves.get(run.moves.start).is_some_and(|m| m.object == object)
        };
        let run = plan.by_object.runs.iter().find(own)?;
        let mut out = Self::default();
        let mut wall_end = None;
        for i in run.moves.clone() {
            let m = plan.moves[i];
            if m.kind == MoveKind::Travel {
                continue;
            }
            let [[x, y, _], [u, v, _]] = [plan.start_of(i)?, m.to];
            let (start, end) = ([x, y], [u, v]);
            out.lines += 1;
            out.line_mm += length_mm([start, end]);
            if matches!(m.kind, MoveKind::Line(_)) {
                wall_end = None;
                continue;
            }
            if wall_end != Some(start) {
                out.starts.push(start);
                out.gaps.extend(wall_end.map(|before| [before, start]));
            }
            out.walls.push([start, end]);
            wall_end = Some(end);
        }
        Some(out)
    }

    pub fn has_walls(&self) -> bool {
        !self.walls.is_empty()
    }

    pub fn wall_starts(&self) -> usize {
        self.starts.len()
    }

    pub fn between_walls_mm(&self) -> f64 {
        // The sum of nothing is -0.
        self.gaps.iter().copied().map(length_mm).sum::<f64>() + 0.
    }

    pub fn plot(&self) -> impl IntoElement + use<> {
        let (walls, gaps, starts) = (self.walls.clone(), self.gaps.clone(), self.starts.clone());
        let points = || walls.iter().flatten().chain(&starts);
        let [low, high] = [0, 1].map(|axis| {
            let along = points().map(move |p| p[axis]);
            [along.clone().min().unwrap_or(0), along.max().unwrap_or(0)]
        });
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let [dx, dy] = [low, high].map(|[min, max]| (max - min) as f32);
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let scale = ((w - 12.) / dx.max(1.)).min((h - 12.) / dy.max(1.)).max(0.);
                let project = |[x, y]: Point| {
                    bounds.origin
                        + point(
                            px((w - scale * dx) / 2. + scale * (x - low[0]) as f32),
                            px((h - scale * dy) / 2. + scale * (high[1] - y) as f32),
                        )
                };
                for (edges, width, color) in [(&walls, 1., TEXT_DIM), (&gaps, 1.6, GAP)] {
                    let mut path = PathBuilder::stroke(px(width));
                    for &[from, to] in edges {
                        path.move_to(project(from));
                        path.line_to(project(to));
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(color));
                    }
                }
                let radius = 3.2;
                let mut marks = PathBuilder::fill();
                for &start in &starts {
                    let centre = project(start);
                    marks.move_to(centre + point(px(0.), px(-radius)));
                    for (x, y) in [(radius, 0.), (0., radius), (-radius, 0.)] {
                        marks.line_to(centre + point(px(x), px(y)));
                    }
                    marks.close();
                }
                if let Ok(path) = marks.build() {
                    window.paint_path(path, rgb(START));
                }
            },
        )
        .w_full()
        .h(px(154.))
        .flex_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn preview_never_connects_objects_or_layers() {
        let engine = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        let a = plate
            .add("first", mesh::Mesh::cuboid([0.; 3], [10., 10., 1.]))
            .unwrap();
        let b = plate.duplicate(a).unwrap();
        let plan = engine.plan_with(
            &plate,
            Default::default(),
            Default::default(),
            &Default::default(),
            Default::default(),
        );
        let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
        for id in [a, b] {
            for layer in [LayerId(0), LayerId(1)] {
                let drawing = Visit::new(&r.machine.print, id, layer).unwrap();
                assert_eq!(drawing.starts.len(), 2);
                assert_eq!(drawing.gaps.len(), 1);
                // The first loop ends before its start, and leaves a gap for the seam.
                let [from, to] = drawing.gaps[0];
                let seam = [0, 1].map(|i| (from[i] - drawing.starts[0][i]).abs());
                assert_eq!(seam.iter().sum::<i64>(), i64::from(r.plan.planning.seam_gap_um));
                assert_eq!(to, drawing.starts[1]);
                assert_eq!(drawing.walls[0][0], drawing.starts[0]);
            }
        }
        assert!(Visit::new(&r.machine.print, a, LayerId(5)).is_none());
        // A single wall leads to no other, and that is no distance below zero.
        let alone = Visit { gaps: Vec::new(), ..Visit::new(&r.machine.print, a, LayerId(0)).unwrap() };
        assert_eq!(format!("{:.1} mm", alone.between_walls_mm()), "0.0 mm");
    }
}

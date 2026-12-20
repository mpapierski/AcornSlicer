//! Top view of one object's wall paths. The starts view shows local
//! traversals. The order view reads a visit and omits wipes and lifts.
use crate::widgets::*;
use gpui::{Div, PathBuilder, canvas, point, prelude::*, px, rgb};
use slicer::{LayerId, MoveKind, Point, PrintPlan, Segment};

const GAP: u32 = 0xffbd70;
const START: u32 = 0x65d79c;

#[derive(Default)]
struct Drawing {
    walls: Vec<Segment>,
    gaps: Vec<Segment>,
    starts: Vec<Point>,
}

pub(super) fn starts(info: Div, walls: &slicer::WallPaths, starts: &slicer::WallStarts) -> Div {
    let Some(first) = starts.loops.first() else {
        return info.child(hint("No walls on this layer."));
    };
    let mut drawing = Drawing::default();
    let mut split = 0;
    let mut open = 0;
    for (wall, start) in walls.loops.iter().zip(starts.loops.iter()) {
        drawing.walls.extend(start.pieces(wall));
        drawing.starts.push(start.entry);
        split += usize::from(start.entry != wall.points[start.edge]);
        open += usize::from(start.entry != start.exit);
    }
    let mm = |[x, y]: Point| format!("{:.3}, {:.3} mm", x as f64 / 1000., y as f64 / 1000.);
    info.child(prop_row("Wall loops", group_thousands(starts.loops.len())))
        .child(prop_row("Mid-edge starts", group_thousands(split)))
        .child(prop_row("Open loops", group_thousands(open)))
        .child(prop_row("Loop 1 entry", mm(first.entry)))
        .child(prop_row("Loop 1 exit", mm(first.exit)))
        .child(drawing.plot())
        .child(hint("Green marks entry points before wall ordering. Coordinates are local to the object."))
}

fn visit(plan: &PrintPlan, object: mesh::ObjectId, layer: LayerId) -> Option<Drawing> {
    let visit = plan
        .by_object
        .runs
        .iter()
        .find(|r| r.layer == layer && plan.moves[r.moves.start].object == object)?;
    let mut drawing = Drawing::default();
    let mut wall_end = None;
    for i in visit.moves.clone() {
        let m = plan.moves[i];
        match m.kind {
            MoveKind::Travel => continue,
            MoveKind::Line(_) => wall_end = None,
            MoveKind::Wall { .. } => {
                let [x, y, _] = plan.start_of(i)?;
                let [u, v, _] = m.to;
                let start = [x, y];
                if wall_end != Some(start) {
                    drawing.starts.push(start);
                    if let Some(prev) = wall_end {
                        drawing.gaps.push([prev, start]);
                    }
                }
                drawing.walls.push([start, [u, v]]);
                wall_end = Some([u, v]);
            }
        }
    }
    (!drawing.walls.is_empty()).then_some(drawing)
}

pub(super) fn order(info: Div, plan: &PrintPlan, object: mesh::ObjectId, layer: LayerId) -> Div {
    let Some(drawing) = visit(plan, object, layer) else {
        return info;
    };
    let mm: f64 = drawing
        .gaps
        .iter()
        .map(|&[[x, y], [u, v]]| ((x - u) as f64).hypot((y - v) as f64) / 1000.)
        .sum();
    info.child(prop_row("Wall-to-wall XY", format!("{mm:.2} mm")))
        .child(drawing.plot())
        .child(hint(
            "Green marks wall starts. Orange links consecutive walls before wipes and lifts.",
        ))
}

impl Drawing {
    fn plot(self) -> impl IntoElement {
        let mut min = [i64::MAX; 2];
        let mut max = [i64::MIN; 2];
        for p in self.walls.iter().flatten() {
            for i in 0..2 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        }
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let [dx, dy] = [0, 1].map(|i| (max[i] - min[i]) as f32);
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let scale = ((w - 12.) / dx.max(1.)).min((h - 12.) / dy.max(1.)).max(0.);
                let project = |[x, y]: Point| {
                    bounds.origin
                        + point(
                            px((w - scale * dx) / 2. + scale * (x - min[0]) as f32),
                            px((h - scale * dy) / 2. + scale * (max[1] - y) as f32),
                        )
                };
                for (edges, width, color) in [(&self.walls, 1., TEXT_DIM), (&self.gaps, 1.6, GAP)] {
                    let mut path = PathBuilder::stroke(px(width));
                    for &[from, to] in edges {
                        path.move_to(project(from));
                        path.line_to(project(to));
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(color));
                    }
                }
                let mut marks = PathBuilder::fill();
                for &p in &self.starts {
                    let centre = project(p);
                    marks.move_to(centre + point(px(0.), px(-3.)));
                    for (x, y) in [(3., 0.), (0., 3.), (-3., 0.)] {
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
            slicer::Planning {
                travel: slicer::Travel::Lift,
                ..Default::default()
            },
        );
        let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
        for id in [a, b] {
            for layer in [LayerId(0), LayerId(1)] {
                let drawing = visit(&r.machine.print, id, layer).unwrap();
                assert_eq!(drawing.starts.len(), 2);
                assert_eq!(drawing.gaps.len(), 1);
                assert_eq!(drawing.gaps[0], [drawing.starts[0], drawing.starts[1]]);
                assert_eq!(drawing.walls[0][0], drawing.starts[0]);
            }
        }
        assert!(visit(&r.machine.print, a, LayerId(5)).is_none());
    }
}

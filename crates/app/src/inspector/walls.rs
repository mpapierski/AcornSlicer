//! Top view of one object's wall paths. The starts view shows local
//! traversals. The order view reads a visit and omits wipes and lifts.
use super::graph::Selection;
use crate::widgets::*;
use gpui::{Div, PathBuilder, canvas, point, prelude::*, px, rgb};
use slicer::{LayerId, MoveKind, Point, PrintPlan, Segment};

const GAP: u32 = 0xffbd70;
const START: u32 = 0x65d79c;

#[derive(Default)]
struct Drawing {
    walls: Vec<Segment>,
    gaps: Vec<Segment>,
    samples: Vec<Point>,
    highlights: Vec<Point>,
    starts: Vec<Point>,
}

pub(super) fn island_order(info: Div, islands: &slicer::IslandOrder) -> Div {
    let Some(first) = islands.contours.first() else {
        return info.child(hint("No slice contours on this layer."));
    };
    let mut drawing = Drawing::default();
    for ring in &islands.contours {
        for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            drawing.walls.push([a, b]);
        }
        drawing.samples.push(ring[0]);
    }
    drawing
        .gaps
        .extend(drawing.samples.array_windows().copied());
    drawing.starts.push(first[0]);
    info.child(prop_row("Slice islands", group_thousands(islands.contours.len())))
        .child(drawing.plot())
        .child(hint(
            "Green marks the first island. Orange joins the contour points used to choose the order. Wall seams and travel are calculated separately.",
        ))
}

pub(super) fn sparse_paths(
    info: Div,
    paths: &slicer::ConnectedInfill,
    original: Option<&slicer::ConnectedInfill>,
) -> Div {
    if paths.chains.is_empty() {
        return info.child(hint("No sparse paths on this layer."));
    }
    let mut drawing = Drawing {
        walls: paths.segments().collect(),
        ..Drawing::default()
    };
    for chain in &paths.chains {
        drawing.starts.push(chain[0]);
    }
    let mut info = info;
    if let Some(original) = original {
        let edges = original
            .segments()
            .collect::<std::collections::BTreeSet<_>>();
        drawing
            .gaps
            .extend(paths.segments().filter(|s| !edges.contains(s)));
        info = info
            .child(prop_row("New segments", group_thousands(drawing.gaps.len())))
            .child(hint("Orange marks fitted segments and restored free ends. Green marks the start of each printable chain."));
    }
    info.child(drawing.plot())
}

pub(super) fn sparse_contours(info: Div, contours: &slicer::SparseContours) -> Div {
    let drawing = Drawing {
        walls: contours.free_end_edges().collect(),
        gaps: contours.turn_edges().collect(),
        ..Drawing::default()
    };
    if drawing.walls.is_empty() {
        return info.child(hint("No sparse contours on this layer."));
    }
    info.child(drawing.plot()).child(hint(
        "Grey marks the free ends. Orange marks the inset for turns.",
    ))
}

fn wall_outlines(paths: &slicer::WallPaths) -> Drawing {
    let mut drawing = Drawing::default();
    for wall in &paths.loops {
        let ring = &wall.points;
        drawing.walls.extend(
            ring.iter()
                .zip(ring.iter().cycle().skip(1))
                .map(|(&a, &b)| [a, b]),
        );
    }
    drawing
}

pub(super) fn transitions(
    info: Div,
    raw: &slicer::WallPaths,
    cuts: &slicer::WallTransitions,
) -> Div {
    if cuts.vertices.is_empty() {
        return info.child(hint("No changes in wall support on this layer."));
    }
    let mut drawing = wall_outlines(raw);
    drawing
        .highlights
        .extend(cuts.vertices.iter().map(|&(i, j)| raw.loops[i].points[j]));
    info.child(prop_row("Support changes", group_thousands(cuts.vertices.len())))
        .child(drawing.plot())
        .child(hint("Orange marks where support from the previous layer changes. Classic fits separate arcs between these points."))
}

pub(super) fn curves(info: Div, contours: &slicer::WallContours) -> Div {
    let count = contours.curves.len();
    let info = info
        .child(prop_row(
            "Loops sampled at 10 nm",
            format!(
                "{} / {}",
                group_thousands(contours.section_loops),
                group_thousands(contours.paths.loops.len())
            ),
        ))
        .child(prop_row("Fitted arcs", group_thousands(count)));
    if count == 0 {
        return info;
    }
    let mut drawing = wall_outlines(&contours.paths);
    for curve in contours.curves.iter() {
        let points = &contours.paths.loops[curve.wall].points;
        for i in curve.output.clone() {
            drawing
                .gaps
                .push([points[i], points[(i + 1) % points.len()]]);
        }
    }
    info.child(prop_row("Arc chords", group_thousands(drawing.gaps.len())))
        .child(prop_row("Curve intervals", contours.curves.fingerprint().short()))
        .child(drawing.plot())
        .child(hint("Orange shows the straight moves that follow the fitted arcs. Grey shows the rest of each loop."))
}

pub(super) fn seam_contours(info: Div, contours: &slicer::SeamGeometry) -> Div {
    let paths = &contours.paths;
    let mut drawing = Drawing::default();
    for wall in paths.loops.iter().filter(|w| w.depth == 0) {
        let ring = &wall.points;
        for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            drawing.walls.push([a, b]);
            drawing.samples.push(a);
        }
    }
    if drawing.walls.is_empty() {
        return info.child(hint("No external walls on this layer."));
    }
    drawing.highlights.extend_from_slice(&contours.crossings);
    info.child(prop_row("External vertices", group_thousands(drawing.samples.len())))
        .child(prop_row(
            "Support crossings",
            group_thousands(contours.crossings.len()),
        ))
        .child(drawing.plot())
        .child(hint(
            "Orange marks where an edge crosses a support boundary on the layer below. Blue marks other vertices available for aligned seams. The chosen opening projects onto the printable wall.",
        ))
}

pub(super) fn beads(
    info: Div,
    walls: &slicer::WallPaths,
    starts: &slicer::WallStarts,
    beads: &slicer::WallBeads,
) -> Div {
    if beads.segments.is_empty() {
        return info.child(hint("All wall segments use their ordinary width."));
    }
    let mut drawing = Drawing::default();
    for (wall, start) in walls.loops.iter().zip(starts.loops.iter()) {
        drawing.walls.extend(start.pieces(wall));
    }
    drawing.gaps.clone_from(&beads.segments);
    info.child(prop_row(
        "Overhang segments",
        group_thousands(beads.segments.len()),
    ))
    .child(prop_row("Bead width", format!("{} µm", beads.width_um)))
    .child(drawing.plot())
    .child(hint(
        "Orange marks the wall segments that use bridge flow after seam trimming.",
    ))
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
        .child(hint(
            "Green marks entry points before wall ordering. Coordinates are local to the object.",
        ))
}

fn microns(xy: [f32; 2]) -> Point {
    xy.map(|v| (v * 1000.).round() as i64)
}

fn outlines(candidates: &slicer::seam::Candidates) -> Drawing {
    let mut drawing = Drawing::default();
    for perimeter in &candidates.perimeters {
        let ring = &candidates.points[perimeter.range.clone()];
        for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            drawing.walls.push([microns(a.xy_mm), microns(b.xy_mm)]);
        }
    }
    drawing
}

pub(super) fn seams(
    mut info: Div,
    report: &slicer::Report,
    stages: &slicer::seam::SeamStages,
    key: Selection,
    layer: LayerId,
) -> Div {
    if key == Selection::SeamVisibility {
        let field = report.run.output(&stages.visibility).unwrap();
        info = info
            .child(prop_row(
                "Surface samples",
                group_thousands(field.samples().len()),
            ))
            .child(prop_row(
                "Search radius",
                format!("{:.3} mm", field.radius_mm),
            ));
    }
    let Some(candidates) = report.run.layer_output(&stages.candidates, layer) else {
        return info.child(hint("No object at this layer."));
    };
    if candidates.points.is_empty() {
        return info.child(hint("No external loops on this layer."));
    }
    let mut drawing = outlines(candidates);
    let at = |i: usize| microns(candidates.points[i].xy_mm);
    if key == Selection::SeamCandidates {
        for p in &candidates.points {
            if p.midpoint {
                drawing.highlights.push(microns(p.xy_mm));
            } else {
                drawing.samples.push(microns(p.xy_mm));
            }
        }
        let holes = candidates.perimeters.iter().filter(|p| p.hole).count();
        return info
            .child(prop_row(
                "External loops",
                group_thousands(candidates.perimeters.len()),
            ))
            .child(prop_row("Hole loops", group_thousands(holes)))
            .child(prop_row("Vertices", group_thousands(drawing.samples.len())))
            .child(prop_row(
                "Midpoints",
                group_thousands(drawing.highlights.len()),
            ))
            .child(drawing.plot())
            .child(hint(
                "Blue marks vertices. Orange marks extra candidates on long edges.",
            ));
    }
    let scores = report.run.layer_output(&stages.scores, layer).unwrap();
    if key == Selection::SeamVisibility {
        for (i, score) in scores.points.iter().enumerate() {
            if score.visibility >= 0.5 {
                drawing.highlights.push(at(i));
            } else {
                drawing.samples.push(at(i));
            }
        }
        return info
            .child(prop_row("Visible candidates", group_thousands(drawing.highlights.len())))
            .child(drawing.plot())
            .child(hint("Surface visibility at this layer’s seam candidates. Orange is at least 50% visible, blue is below 50%."));
    }
    if key == Selection::SeamAlignment {
        return alignment(info, report, stages, layer, scores, drawing);
    }
    for (i, score) in scores.points.iter().enumerate() {
        if score.overhang_mm > 0. {
            drawing.highlights.push(at(i));
        } else {
            drawing.samples.push(at(i));
        }
    }
    drawing
        .starts
        .extend(scores.winners.iter().copied().map(at));
    let winner = scores.points[scores.winners[0]];
    info.child(prop_row("Candidates", group_thousands(scores.points.len())))
        .child(prop_row("Overhanging", group_thousands(drawing.highlights.len())))
        .child(prop_row("Loop 1 penalty", format!("{:.3}", winner.penalty)))
        .child(prop_row("Loop 1 visibility", format!("{:.1}%", winner.visibility * 100.)))
        .child(prop_row("Loop 1 overhang", format!("{:.3} mm", winner.overhang_mm)))
        .child(drawing.plot())
        .child(hint("Green marks the initial choice on each loop. Orange marks overhangs and blue marks supported points."))
}

fn alignment(
    mut info: Div,
    report: &slicer::Report,
    stages: &slicer::seam::SeamStages,
    layer: LayerId,
    scores: &slicer::seam::Scores,
    mut drawing: Drawing,
) -> Div {
    let alignment = report.run.output(&stages.alignment).unwrap();
    let aligned = &alignment.layers[layer.0];
    let mut moved = 0;
    for (seam, &winner) in aligned.iter().zip(&scores.winners) {
        let initial = microns(scores.candidates.points[winner].xy_mm);
        let [x, y, _] = seam.position_mm;
        let target = microns([x, y]);
        if initial != target {
            drawing.highlights.push(initial);
            drawing.gaps.push([initial, target]);
            moved += 1;
        }
        drawing.starts.push(target);
    }
    let active = aligned.iter().filter_map(|s| s.chain).count();
    info = info
        .child(prop_row(
            "Object chains",
            group_thousands(alignment.chains.len()),
        ))
        .child(prop_row("Chains on layer", group_thousands(active)))
        .child(prop_row("Moved seams", group_thousands(moved)));
    if let Some(id) = aligned.iter().find_map(|s| s.chain) {
        let chain = &alignment.chains[id];
        info = info
            .child(prop_row(
                "Chain and layers",
                format!(
                    "#{} · {}–{}",
                    id + 1,
                    chain.layers.start + 1,
                    chain.layers.end
                ),
            ))
            .child(prop_row("Seed layer", (chain.seed_layer.0 + 1).to_string()))
            .child(prop_row("Spline segments", chain.segments.to_string()));
        if let Some(skipped) = alignment.skipped_layer(id) {
            info = info.child(prop_row("Skipped layer", (skipped.0 + 1).to_string()));
        }
    }
    info.child(drawing.plot())
        .child(hint("Green marks aligned positions. Orange lines start at the initial selections and show how far they moved."))
}

pub(super) fn targets(info: Div, walls: &slicer::WallPaths, points: &[Point]) -> Div {
    if points.is_empty() {
        return info.child(hint("No walls on this layer."));
    }
    let mut drawing = Drawing::default();
    for (wall, &target) in walls.loops.iter().zip(points) {
        let ring = &wall.points;
        drawing.walls.extend(
            ring.iter()
                .zip(ring.iter().cycle().skip(1))
                .map(|(&a, &b)| [a, b]),
        );
        if wall.depth == 0 {
            drawing.starts.push(target);
        } else {
            drawing.highlights.push(target);
        }
    }
    info.child(prop_row("External targets", group_thousands(drawing.starts.len())))
        .child(prop_row("Inner targets", group_thousands(drawing.highlights.len())))
        .child(drawing.plot())
        .child(hint("Green marks external targets and orange marks inner targets. Wall starts projects each target onto its loop."))
}

pub(super) fn local_order(
    info: Div,
    part: &slicer::PlacedPaths,
    layer: LayerId,
    paths: &[slicer::LocalPath],
) -> Div {
    let mut drawing = Drawing::default();
    let mut last = None;
    part.for_each_segment(layer, paths, |a, b, _, _| {
        if let Some(prev) = last {
            if prev != a {
                drawing.gaps.push([prev, a]);
            }
        } else {
            drawing.starts.push(a);
        }
        drawing.walls.push([a, b]);
        last = Some(b);
    });
    let Some(exit) = last else {
        return info.child(hint("No paths on this layer."));
    };
    drawing.samples.push(exit);
    info.child(drawing.plot()).child(hint(
        "Green marks entry, blue marks exit and orange shows direct gaps between paths.",
    ))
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
            MoveKind::Wall { .. } | MoveKind::OverhangWall { .. } => {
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
        for p in self
            .walls
            .iter()
            .flatten()
            .chain(&self.starts)
            .chain(&self.highlights)
        {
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
                for (points, radius, color) in [
                    (&self.samples, 1.8, 0x78baff),
                    (&self.highlights, 2.2, GAP),
                    (&self.starts, 3.2, START),
                ] {
                    if points.is_empty() {
                        continue;
                    }
                    let mut marks = PathBuilder::fill();
                    for &p in points {
                        let centre = project(p);
                        marks.move_to(centre + point(px(0.), px(-radius)));
                        for (x, y) in [(radius, 0.), (0., radius), (-radius, 0.)] {
                            marks.line_to(centre + point(px(x), px(y)));
                        }
                        marks.close();
                    }
                    if let Ok(path) = marks.build() {
                        window.paint_path(path, rgb(color));
                    }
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

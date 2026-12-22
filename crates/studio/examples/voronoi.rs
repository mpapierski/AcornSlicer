// SPDX-License-Identifier: AGPL-3.0-only
//! Prints the Voronoi diagram of each list of segments on stdin, `n` and then `n` times
//! `ax ay bx by`, for comparison with Boost.Polygon.
use clipper6::{Line, Point};
use studio::voronoi::{Diagram, Side, Source, sides};

fn main() {
    let input = std::io::read_to_string(std::io::stdin()).unwrap();
    let mut numbers = input.split_whitespace().map(|n| n.parse::<i32>().unwrap());
    while let Some(n) = numbers.next() {
        let mut point = || Point { x: numbers.next().unwrap(), y: numbers.next().unwrap() };
        let lines: Vec<_> = (0..n).map(|_| Line::new(point(), point())).collect();
        let d = Diagram::of_segments(&lines);
        let kinds = sides(&d, &lines);
        let index = |i: Option<usize>| i.map_or(-1, |i| i as i64);
        let cells = d.cells.iter().map(|c| {
            let source = match c.source {
                Source::Segment => 8,
                Source::Start => 1,
                Source::End => 2,
            };
            format!("[{},{source},{}]", c.segment, index(c.incident_edge))
        });
        let edges = d.edges.iter().enumerate().map(|(i, e)| {
            let twin = i ^ 1;
            let primary = u8::from(e.primary);
            format!("[{},{},{},{},{twin},{primary}]", e.cell, index(e.vertex0), e.next, e.prev)
        });
        let vertices = d.vertices.iter().zip(kinds).map(|(v, side)| {
            let side = match side {
                Side::OnContour => 0,
                Side::Inside => 1,
                Side::Outside => 2,
                Side::Unknown => 3,
            };
            format!("[{},{},{side}]", v.x, v.y)
        });
        let join = |list: Vec<String>| list.join(",");
        println!(
            "{{\"cells\":[{}],\"edges\":[{}],\"vertices\":[{}]}}",
            join(cells.collect()),
            join(edges.collect()),
            join(vertices.collect())
        );
    }
}

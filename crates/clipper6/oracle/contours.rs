// SPDX-License-Identifier: AGPL-3.0-only
//! Loops of the layers of a mesh, as input for `layer_chain` in `harness.cpp`. A plain
//! slicer in scaled coordinates: its loops are realistic, not the ones Studio finds.
use std::collections::HashMap;

/// 1 / SCALING_FACTOR
const SCALE: f64 = 1e5;
const LAYER_HEIGHT: f64 = 0.2;

type Loop = Vec<[i32; 2]>;
type Facet = [[f32; 3]; 3];

fn binary_facets(stl: &[u8]) -> Option<Vec<Facet>> {
    let count = u32::from_le_bytes(stl.get(80..84)?.try_into().ok()?) as usize;
    let facets = stl.get(84..84 + 50 * count)?;
    let coordinate = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let vertex = |b: &[u8]| [coordinate(b), coordinate(&b[4..]), coordinate(&b[8..])];
    let facet = |b: &[u8; 50]| [vertex(&b[12..]), vertex(&b[24..]), vertex(&b[36..])];
    Some(facets.as_chunks().0.iter().map(facet).collect())
}

fn text_facets(stl: &[u8]) -> Vec<Facet> {
    let text = String::from_utf8_lossy(stl);
    let vertices: Vec<[f32; 3]> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("vertex"))
        .map(|line| {
            let mut values = line
                .split_whitespace()
                .map(|v| v.parse().expect("a coordinate"));
            [(); 3].map(|()| values.next().expect("three coordinates"))
        })
        .collect();
    vertices.as_chunks().0.to_vec()
}

/// Closed loops of every layer from the bottom to the top, cut in the middle of the layer.
pub fn layers(stl: &[u8]) -> Vec<Vec<Loop>> {
    let facets = binary_facets(stl).unwrap_or_else(|| text_facets(stl));
    let heights = || facets.iter().flatten().map(|v| f64::from(v[2]));
    let bottom = heights().fold(f64::INFINITY, f64::min);
    let top = heights().fold(f64::NEG_INFINITY, f64::max);
    let count = ((top - bottom) / LAYER_HEIGHT).round() as usize;
    let height = |layer: usize| bottom + LAYER_HEIGHT * (layer as f64 + 0.5);

    // The same vertices make the same edges, wherever they come from.
    let mut segments: Vec<HashMap<[[u32; 3]; 2], _>> = vec![HashMap::new(); count];
    for facet in &facets {
        let z = facet.map(|v| f64::from(v[2]));
        let (low, high) = (z[0].min(z[1]).min(z[2]), z[0].max(z[1]).max(z[2]));
        let first = ((low - bottom) / LAYER_HEIGHT - 1.0).max(0.0) as usize;
        for (layer, segments) in segments.iter_mut().enumerate().skip(first) {
            let plane = height(layer);
            if plane > high {
                break;
            }
            let crossing = |up: bool| {
                let edges = [(0, 1), (1, 2), (2, 0)];
                let edge = edges
                    .iter()
                    .find(|e| (z[e.0] < plane, z[e.1] < plane) == (up, !up));
                edge.map(|&(a, b)| {
                    if up {
                        [facet[a], facet[b]]
                    } else {
                        [facet[b], facet[a]]
                    }
                })
            };
            // The surface is on the left of a segment from the edge that goes down to the
            // one that goes up. Edges are written from their lower end.
            if let (Some(down), Some(up)) = (crossing(false), crossing(true)) {
                let key = |e: [[f32; 3]; 2]| e.map(|v| v.map(|c| (c + 0.0).to_bits()));
                let [a, b] = down.map(|v| v.map(f64::from));
                let t = (plane - a[2]) / (b[2] - a[2]);
                let at = |k: usize| ((a[k] + (b[k] - a[k]) * t) * SCALE).round() as i32;
                segments.insert(key(down), (key(up), [at(0), at(1)]));
            }
        }
    }
    let chain = |mut next: HashMap<_, (_, _)>| {
        let mut starts: Vec<_> = next.keys().copied().collect();
        starts.sort_unstable();
        let mut loops = Vec::new();
        for start in starts {
            let (mut points, mut at) = (Loop::new(), start);
            while let Some((to, point)) = next.remove(&at) {
                points.push(point);
                at = to;
            }
            if at == start && points.len() > 2 {
                loops.push(points);
            }
        }
        loops
    };
    segments.into_iter().map(chain).collect()
}

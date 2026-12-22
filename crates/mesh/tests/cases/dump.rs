// SPDX-License-Identifier: AGPL-3.0-only
//! The output format of `oracle/main.cpp`, written by the port.
use mesh::studio::{Line, StlFile, cut_lines, make_loops};
use mesh::{Aabb, IndexedMesh, ObjectFrame, PlaneSide};

/// FNV-1a
pub fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn i32(&mut self, v: impl TryInto<i32>) {
        let v = v.try_into().unwrap_or(i32::MIN);
        self.0.extend(v.to_le_bytes());
    }
    fn i32s(&mut self, v: impl IntoIterator<Item = i32>) {
        v.into_iter().for_each(|v| self.i32(v));
    }
    fn f32s(&mut self, v: impl IntoIterator<Item = f32>) {
        v.into_iter().for_each(|v| self.0.extend(v.to_le_bytes()));
    }
    fn points(&mut self, points: &[[i64; 2]]) {
        self.i32(points.len());
        points.iter().flatten().for_each(|&v| self.i32(v));
    }
}

/// Everything from the import to the loops of each plane.
pub fn dump(stl: &[u8], planes: &[f32]) -> Vec<u8> {
    let mut out = Writer::default();
    let Ok(mut file) = StlFile::open(stl) else {
        return b"FAIL".into();
    };
    let copy = file.clone();
    file.repair();
    out.0.extend(b"ADMS");
    let s = file.stats;
    out.i32(s.number_of_facets);
    for (f, n) in file
        .facets
        .iter()
        .zip(&file.neighbors)
        .take(s.number_of_facets)
    {
        out.f32s(f.vertex.into_iter().flatten().chain(f.normal));
        out.i32s(n.neighbor.into_iter().chain(n.which_vertex_not));
    }
    for k in 0..3 {
        out.f32s([s.min[k], s.max[k], s.size[k]]);
    }
    out.f32s([s.bounding_diameter, s.shortest_edge, s.volume]);
    out.i32(s.connected_edges);
    out.i32s(s.connected_facets.into_iter().chain(s.bad_edges));
    out.i32(s.original_num_facets);
    out.i32s([
        s.edges_fixed,
        s.degenerate_facets,
        s.facets_removed,
        s.facets_reversed,
        s.backwards_edges,
        s.normals_fixed,
        s.number_of_parts,
    ]);

    let mesh = IndexedMesh::from_stl(copy);
    out.0.extend(b"ITS ");
    out.i32(mesh.vertices.len());
    out.f32s(mesh.vertices.iter().copied().flatten());
    out.i32(mesh.triangles.len());
    mesh.triangles.iter().flatten().for_each(|&v| out.i32(v));
    let bounds =
        Aabb::from_points(mesh.vertices.iter().copied()).unwrap_or(Aabb::new([0.; 3], [0.; 3]));
    out.f32s(
        (0..3)
            .flat_map(|k| [bounds.min[k], bounds.max[k]])
            .map(unsigned_zero),
    );
    out.f32s([mesh.volume()]);
    let (stats, _) = mesh.stats();
    for v in [
        stats.parts,
        stats.open_edges,
        stats.non_manifold_edges,
        stats.same_direction_edges,
    ] {
        out.i32(v);
    }
    if mesh.triangles.is_empty() {
        return out.0;
    }

    let frame = ObjectFrame::new(bounds);
    out.0.extend(b"TRAF");
    frame
        .translation()
        .iter()
        .for_each(|v| out.0.extend(v.to_le_bytes()));
    frame.shift().iter().for_each(|&v| out.i32(v));
    out.0.extend(b"EDGE");
    let edges = mesh.face_edge_ids();
    out.i32(edges.len());
    out.i32s(edges.iter().copied().flatten());
    out.0.extend(b"SCAL");
    let vertices = frame.transform(&mesh, 0.);
    out.f32s(vertices.iter().copied().flatten().map(unsigned_zero));
    out.0.extend(b"LINE");
    let lines = cut_lines(
        &mesh,
        &vertices,
        &edges,
        planes,
        PlaneSide::Below,
        |_| {},
        || false,
    )
    .unwrap();
    for layer in &lines {
        out.i32(layer.len());
        for &Line {
            a,
            b,
            a_id,
            b_id,
            edge_a_id,
            edge_b_id,
        } in layer
        {
            a.into_iter().chain(b).for_each(|v| out.i32(v));
            out.i32s([a_id, b_id, edge_a_id, edge_b_id]);
        }
    }
    let sections: Vec<_> = lines.iter().map(|l| make_loops(l)).collect();
    out.0.extend(b"LOOP");
    for s in &sections {
        out.i32(s.loops.len());
        s.loops.iter().for_each(|l| out.points(l));
    }
    out.0.extend(b"OPEN");
    for s in &sections {
        out.i32(s.open.len());
        s.open.iter().for_each(|l| out.points(l));
    }
    out.0
}

/// Studio keeps the sign of the zero it saw last. The port need not.
fn unsigned_zero(v: f32) -> f32 {
    v + 0.
}

/// The middles of 0.2 mm layers and up to 200 heights of vertices, each with
/// its two neighbouring floats.
pub fn planes(stl: &[u8]) -> Vec<f32> {
    let Ok(file) = StlFile::open(stl) else {
        return vec![0.1];
    };
    let mesh = IndexedMesh::from_stl(file);
    let Some(bounds) = Aabb::from_points(mesh.vertices.iter().copied()) else {
        return vec![0.1];
    };
    let mut heights: Vec<f32> = ObjectFrame::new(bounds)
        .transform(&mesh, 0.)
        .into_iter()
        .map(|p| unsigned_zero(p[2]))
        .collect();
    heights.sort_by(f32::total_cmp);
    heights.dedup();
    let top = *heights.last().unwrap();
    let step = heights.len().div_ceil(200);
    let mut out: Vec<f32> = heights
        .into_iter()
        .step_by(step)
        .flat_map(|z| [z.next_down(), z, z.next_up()])
        .collect();
    out.extend(
        (0..2000)
            .map(|i| ((400 * i + 200) as f64 / 2000.) as f32)
            .take_while(|&z| z < top),
    );
    out.sort_by(f32::total_cmp);
    out.dedup();
    out
}

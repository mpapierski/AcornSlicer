// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-21, of the indexed triangle set functions behind
//! `TriangleMesh::from_stl` and `slice_mesh` in Bambu Studio v02.09.02.62:
//! `src/libslic3r/{TriangleMesh,MeshDiagnostics}.cpp` (Prusa Research,
//! Bambu Lab, Alessandro Ranellucci and contributors, AGPL-3.0).
use super::{StlFile, cross, dot, sort_by, sub};
use crate::Vec3;

/// Triangles that refer to shared vertices, counter-clockwise from outside.
/// Two vertices may have equal coordinates where separate fans touch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IndexedMesh {
    pub vertices: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
}

/// The connectivity counts of `TriangleMeshStats` and `its_edge_diagnostics`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SurfaceStats {
    /// Parts that hang together over edges used once in each direction.
    pub parts: usize,
    /// Edges of a single triangle.
    pub open_edges: usize,
    /// Edges of more than two triangles.
    pub non_manifold_edges: usize,
    /// Edges that two triangles run along in the same direction.
    pub same_direction_edges: usize,
    /// Edges not used equally often in both directions. Not in Studio.
    pub unbalanced_edges: usize,
}

#[derive(Clone, Copy)]
struct Edge {
    vertices: [u32; 2],
    face: u32,
    slot: u8,
    forward: bool,
}

impl IndexedMesh {
    /// Repairs and connects a triangle soup as if it came from an STL file.
    pub fn import(positions: &[Vec3]) -> Self {
        Self::from_stl(StlFile::from_soup(positions))
    }

    /// `TriangleMesh::from_stl`
    pub fn from_stl(mut stl: StlFile) -> Self {
        stl.repair();
        let mut mesh = stl.shared_vertices();
        if mesh.volume() < 0. {
            for t in &mut mesh.triangles {
                t.swap(1, 2);
            }
        }
        mesh
    }

    pub fn corners(&self, triangle: usize) -> [Vec3; 3] {
        self.triangles[triangle].map(|v| self.vertices[v as usize])
    }

    /// Three positions per triangle.
    pub fn positions(&self) -> impl ExactSizeIterator<Item = [Vec3; 3]> {
        (0..self.triangles.len()).map(|t| self.corners(t))
    }

    /// `its_volume`
    pub fn volume(&self) -> f32 {
        let Some(&origin) = self.vertices.first() else {
            return 0.;
        };
        let mut volume = 0_f32;
        for [a, b, c] in self.positions() {
            let normal = cross(sub(b, a), sub(c, a));
            let squared = dot(normal, normal);
            let length = squared.sqrt();
            let unit = if squared > 0. {
                normal.map(|v| v / length)
            } else {
                normal
            };
            let area = (0.5 * f64::from(length)) as f32;
            volume += (area * dot(unit, sub(a, origin))) / 3.;
        }
        volume
    }

    fn edges(&self) -> impl Iterator<Item = Edge> {
        self.triangles.iter().enumerate().flat_map(|(face, t)| {
            (0..3).map(move |i| {
                let (a, b) = (t[i], t[(i + 1) % 3]);
                Edge {
                    vertices: [a.min(b), a.max(b)],
                    face: face as u32,
                    slot: i as u8,
                    forward: a <= b,
                }
            })
        })
    }

    /// `its_face_edge_ids`: a number for each edge of each triangle, shared
    /// by at most two of them. Of several candidates the first in sorted
    /// order wins, so ties follow `std::sort`.
    pub fn face_edge_ids(&self) -> Vec<[i32; 3]> {
        const TAKEN: u32 = u32::MAX;
        let mut edges: Vec<Edge> = self.edges().collect();
        sort_by(&mut edges, |a, b| a.vertices < b.vertices);
        let mut ids = vec![[-1; 3]; self.triangles.len()];
        let mut count = 0;
        for i in 0..edges.len() {
            let edge = edges[i];
            if edge.face == TAKEN {
                continue;
            }
            let equal = || (i + 1..edges.len()).take_while(|&j| edges[j].vertices == edge.vertices);
            let free = |&j: &usize| edges[j].face != TAKEN;
            let partner = equal()
                .find(|j| free(j) && edges[*j].forward != edge.forward)
                .or_else(|| equal().find(free));
            ids[edge.face as usize][edge.slot as usize] = count;
            if let Some(j) = partner {
                ids[edges[j].face as usize][edges[j].slot as usize] = count;
                edges[j].face = TAKEN;
            }
            count += 1;
        }
        ids
    }

    /// `its_edge_diagnostics` and `its_number_of_patches`, plus the part of
    /// each triangle.
    pub fn stats(&self) -> (SurfaceStats, Vec<u32>) {
        let mut stats = SurfaceStats::default();
        let mut edges: Vec<Edge> = self
            .edges()
            .filter(|e| {
                let [a, b, c] = self.triangles[e.face as usize];
                a != b && b != c && c != a
            })
            .collect();
        edges.sort_unstable_by_key(|e| (e.vertices, e.face, e.slot));
        let mut neighbors = vec![[u32::MAX; 3]; self.triangles.len()];
        for group in edges.chunk_by(|a, b| a.vertices == b.vertices) {
            let uses = |forward: bool| group.iter().filter(move |e| e.forward == forward);
            let (forward, backward) = (uses(true).count(), uses(false).count());
            stats.same_direction_edges += usize::from(forward >= 2 || backward >= 2);
            stats.unbalanced_edges += usize::from(forward != backward);
            stats.open_edges += usize::from(group.len() == 1);
            stats.non_manifold_edges += usize::from(group.len() > 2);
            for (a, b) in uses(true).zip(uses(false)) {
                neighbors[a.face as usize][a.slot as usize] = b.face;
                neighbors[b.face as usize][b.slot as usize] = a.face;
            }
        }
        let mut part = vec![u32::MAX; self.triangles.len()];
        let mut pending = Vec::new();
        for first in 0..part.len() {
            if part[first] != u32::MAX {
                continue;
            }
            part[first] = stats.parts as u32;
            pending.push(first);
            while let Some(face) = pending.pop() {
                for next in neighbors[face] {
                    if next != u32::MAX && part[next as usize] == u32::MAX {
                        part[next as usize] = stats.parts as u32;
                        pending.push(next as usize);
                    }
                }
            }
            stats.parts += 1;
        }
        (stats, part)
    }
}

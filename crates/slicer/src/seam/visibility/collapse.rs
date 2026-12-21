// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, ShortEdgeCollapse.cpp,
//! NormalUtils.cpp and SeamPlacer.cpp (Bambu Lab, Prusa Research and
//! contributors). This transient mesh is only for visibility queries.
//! The submitted mesh remains the source for slicing and validation.

use super::{cross, dot, length, unit};
use glam::Vec3;
use mesh::Mesh;
use std::collections::HashMap;

type Face = [usize; 3];

/// Forward Fisher-Yates with the rejection rule used by libc++ on macOS.
/// Fix the shuffle on all platforms, independent of host C++ libraries.
fn shuffle(indices: &mut [usize], random: &mut impl FnMut() -> u64) {
    for i in 0..indices.len().saturating_sub(1) {
        let n = indices.len() - i;
        let mask = n.next_power_of_two() - 1;
        loop {
            let j = random() as usize & mask;
            if j < n {
                indices.swap(i, i + j);
                break;
            }
        }
    }
}

fn root(parent: &mut [usize], mut i: usize) -> usize {
    while i != parent[i] {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Pair edges in file order as in admesh/connect.cpp. Each connected
/// fan in admesh/shared.cpp owns a separate vertex, even if the same
/// coordinates occur in another closed shell. Keep the original mesh
/// for open or inconsistently wound inputs.
fn split_fans(vertices: &[Vec3], faces: &mut [Face]) -> Option<(Vec<Vec3>, Vec<Face>)> {
    let mut unmatched = HashMap::new();
    let mut opposite = vec![[usize::MAX; 3]; faces.len()];
    for (i, face) in faces.iter().enumerate() {
        for j in 0..3 {
            let (a, b) = (face[j], face[(j + 1) % 3]);
            let edge = (a.min(b), a.max(b));
            if let Some(first) = unmatched.remove(&edge) {
                let (other, side): (usize, usize) = (first / 3, first % 3);
                if faces[other][side] != b {
                    return None;
                }
                opposite[i][j] = first;
                opposite[other][side] = 3 * i + j;
            } else {
                unmatched.insert(edge, 3 * i + j);
            }
        }
    }
    if !unmatched.is_empty() {
        return None;
    }
    // Crossing the outgoing edge and stepping to its end in the other
    // face is a permutation of the corners. Every cycle is one fan.
    let mut seen = vec![[false; 3]; faces.len()];
    let mut fans = Vec::with_capacity(vertices.len());
    for i in 0..faces.len() {
        for j in 0..3 {
            if seen[i][j] {
                continue;
            }
            let id = fans.len();
            fans.push(vertices[faces[i][j]]);
            let (mut f, mut k) = (i, j);
            while !seen[f][k] {
                seen[f][k] = true;
                faces[f][k] = id;
                let other = opposite[f][k];
                (f, k) = (other / 3, (other % 3 + 1) % 3);
            }
        }
    }
    for corner in opposite.as_flattened_mut() {
        *corner /= 3;
    }
    Some((fans, opposite))
}

/// Approximate sharpness by the worst alignment between a vertex
/// normal and one of its faces. Keep the scores fixed across passes.
fn scores(vertices: &[Vec3], faces: &[Face]) -> Vec<f32> {
    let mut normals = vec![Vec3::ZERO; vertices.len()];
    let mut weights = vec![0.; vertices.len()];
    for &face in faces {
        let [a, b, c] = face.map(|i| vertices[i]);
        let normal = unit(cross(b - a, c - a));
        let lengths = [length(a - b), length(b - c), length(c - a)];
        for (k, i) in face.into_iter().enumerate() {
            let w = lengths[k] * lengths[(k + 2) % 3];
            normals[i] += normal * w;
            weights[i] += w;
        }
    }
    for (n, w) in normals.iter_mut().zip(weights) {
        if w > 0. {
            *n /= w;
        }
    }
    let mut result = vec![1_f32; vertices.len()];
    for &face in faces {
        let [a, b, c] = face.map(|i| vertices[i]);
        // its_face_normal normalizes the already unit face_normal again.
        let normal = unit(unit(cross(b - a, c - b)));
        for i in face {
            result[i] = result[i].min(dot(normal, normals[i]));
        }
    }
    result
}

/// On collapse the faces across the two remaining edges become neighbors.
fn remove(adjacent: &mut [Face], gone: &mut [bool], face: usize, across: usize) {
    gone[face] = true;
    let [x, y, z] = adjacent[face];
    let a = if x == across { y } else { x };
    let b = if z == across { y } else { z };
    for (i, next) in [(a, b), (b, a)] {
        // Studio uses a strict positive-index test for rewrites.
        if i > 0
            && let Some(n) = adjacent[i].iter_mut().find(|n| **n == face)
        {
            *n = next;
        }
    }
}

fn indexed(mesh: &Mesh) -> Option<(Vec<Vec3>, Vec<Face>)> {
    let mut ids = HashMap::new();
    let mut vertices = vec![];
    let mut faces = Vec::with_capacity(mesh.triangle_count());
    for &tri in mesh.positions.as_chunks::<3>().0 {
        if !tri.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        let face = tri.map(|v| {
            *ids.entry(v.map(super::super::bits)).or_insert_with(|| {
                vertices.push(Vec3::from(v));
                vertices.len() - 1
            })
        });
        faces.push(face);
    }
    // admesh/connect.cpp::stl_check_facets_exact uses swap-remove. The
    // order of surviving faces matters to the subsequent seeded shuffle.
    let mut i = 0;
    while i < faces.len() {
        let [a, b, c] = faces[i];
        if a == b || b == c || a == c {
            faces.swap_remove(i);
        } else {
            i += 1;
        }
    }
    // ModelVolume::center_geometry_after_creation stores local vertices.
    // The volume transform restores them before edge collapse. Keep
    // both f32 steps, even for an otherwise untransformed mesh.
    let bounds = mesh.bounds()?;
    let shift = (Vec3::from(bounds.min) + Vec3::from(bounds.max)) * 0.5;
    for v in &mut vertices {
        *v = (*v - shift) + shift;
    }
    Some((vertices, faces))
}

pub(super) fn proxy(mesh: &Mesh, target: usize) -> Option<Mesh> {
    if mesh.triangle_count() <= target || !mesh.positions.len().is_multiple_of(3) {
        return None;
    }
    let (vertices, mut faces) = indexed(mesh)?;
    if faces.len() <= target {
        return None;
    }
    let (vertices, mut adjacent) = split_fans(&vertices, &mut faces)?;
    let scores = scores(&vertices, &faces);
    let mut parent: Vec<_> = (0..vertices.len()).collect();
    let mut gone = vec![false; faces.len()];
    let mut active: Vec<_> = (0..faces.len()).collect();
    let mut random = super::sampling::words();
    let mut ratio = 1_f32;
    let mut edge = 0.2_f32;
    while active.len() > target {
        // A pass with little progress nearly doubles the eligible length.
        edge = (f64::from(edge) * (2. - f64::from(ratio))) as f32;
        let limit = edge * edge;
        if !limit.is_finite() {
            return None;
        }
        shuffle(&mut active, &mut random);
        let mut budget = active.len() - target;
        for &face in &active {
            if gone[face] {
                continue;
            }
            for k in 0..3 {
                let mut keep = root(&mut parent, faces[face][k]);
                let mut discard = root(&mut parent, faces[face][(k + 1) % 3]);
                let d = vertices[keep] - vertices[discard];
                if dot(d, d) > limit {
                    continue;
                }
                if scores[discard] < scores[keep] {
                    std::mem::swap(&mut discard, &mut keep);
                }
                parent[discard] = keep;
                let other = adjacent[face][k];
                remove(&mut adjacent, &mut gone, face, other);
                remove(&mut adjacent, &mut gone, other, face);
                budget = budget.saturating_sub(2);
                break;
            }
            if budget == 0 {
                break;
            }
        }
        let n = active.len();
        active.retain(|&i| !gone[i]);
        ratio = (n - active.len()) as f32 / n as f32;
    }
    let mut result = Mesh::new();
    for i in active {
        let [a, b, c] = faces[i].map(|j| vertices[root(&mut parent, j)]);
        if a != b && b != c && a != c {
            result.push_triangle(a.into(), b.into(), c.into());
        }
    }
    (!result.is_empty()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_shuffle_matches_libcpp() {
        let mut faces: Vec<_> = (0..14).collect();
        shuffle(&mut faces, &mut super::super::sampling::words());
        assert_eq!(faces, [1, 6, 12, 5, 11, 13, 9, 7, 8, 3, 0, 2, 10, 4]);
    }

    #[test]
    fn cuboid_collapses_in_studio_face_order_without_mutating_the_source() {
        let mesh = Mesh::cuboid([0.; 3], [2., 3., 4.]);
        let reduced = proxy(&mesh, 8).unwrap();
        // ShortEdgeCollapse.cpp through libc++ on the same twelve faces.
        // Each corner packs the high-X, high-Y, high-Z bits respectively.
        let corners: Vec<_> = reduced
            .positions
            .iter()
            .map(|&[x, y, z]| u8::from(x > 0.) | u8::from(y > 0.) << 1 | u8::from(z > 0.) << 2)
            .collect();
        assert_eq!(
            corners,
            [
                1, 3, 7, 2, 3, 1, 1, 7, 5, 3, 4, 7, 3, 2, 4, 2, 1, 5, 4, 5, 7, 2, 5, 4
            ]
        );
        assert_eq!(proxy(&mesh, 8).unwrap().positions, reduced.positions);
        assert_eq!(mesh.triangle_count(), 12);
        assert!(proxy(&mesh, 12).is_none());
    }

    #[test]
    fn touching_solids_retain_independent_vertex_fans() {
        for z in [0., 4.] {
            let mut mesh = Mesh::cuboid([0.; 3], [2., 3., 4.]);
            let other = Mesh::cuboid([2., 3., z], [4., 6., z + 4.]);
            mesh.positions.extend_from_slice(&other.positions);
            mesh.normals.extend_from_slice(&other.normals);
            let original = mesh.positions.clone();
            let (vertices, mut faces) = indexed(&mesh).unwrap();
            // The shells meet along one edge, then at a single point.
            assert_eq!(vertices.len(), if z == 0. { 14 } else { 15 });
            let (fans, adjacent) = split_fans(&vertices, &mut faces).unwrap();
            assert_eq!(fans.len(), 16);
            for (i, face) in faces.iter().enumerate() {
                assert!(face.iter().all(|v| v / 8 == i / 12));
                assert!(adjacent[i].iter().all(|f| f / 12 == i / 12));
            }
            let a = proxy(&mesh, 16).unwrap();
            assert_eq!(a.triangle_count(), 16);
            assert_eq!(proxy(&mesh, 16).unwrap().positions, a.positions);
            if z == 0. {
                // Pinned shared vertex traversal and short-edge collapse.
                assert_eq!(
                    &a.positions[..3],
                    &[[4., 3., 0.], [4., 6., 4.], [2., 3., 4.]]
                );
                assert_eq!(
                    &a.positions[45..],
                    &[[2., 3., 4.], [4., 6., 4.], [2., 6., 4.]]
                );
            }
            assert_eq!(mesh.positions, original);
        }
    }

    #[test]
    fn inconsistent_winding_keeps_the_source_mesh() {
        let mut mesh = Mesh::cuboid([0.; 3], [1.; 3]);
        mesh.positions.swap(0, 1);
        assert!(proxy(&mesh, 8).is_none());
    }

    #[test]
    fn skip_ambiguous_meshes_and_remove_duplicate_vertex_faces_before_shuffling() {
        let mut mesh = Mesh::cuboid([0.; 3], [2., 3., 4.]);
        let expected = proxy(&mesh, 8).unwrap();
        mesh.push_triangle([0.; 3], [0., 3., 4.], [0.; 3]);
        assert_eq!(proxy(&mesh, 8).unwrap().positions, expected.positions);
        let first = &mesh.positions[..3];
        mesh.push_triangle(first[0], first[1], first[2]);
        assert!(proxy(&mesh, 8).is_none());
        mesh.positions.truncate(33);
        mesh.normals.truncate(11);
        assert!(proxy(&mesh, 8).is_none());
    }
}

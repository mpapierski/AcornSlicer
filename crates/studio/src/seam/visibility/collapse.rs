// SPDX-License-Identifier: AGPL-3.0-only
//! A coarser mesh for casting rays: Bambu Studio v02.09.02.62,
//! src/libslic3r/ShortEdgeCollapse.cpp, NormalUtils.cpp and `create_face_neighbors_index()` of
//! MeshSplitImpl.hpp (Prusa Research, Bambu Lab and contributors).
use super::{SEED, Triangle, cross, dot, face_normal, norm, normalized, sub};
use crate::random::Mt19937;
use crate::seam::Point3;

const NONE: i32 = -1;

/// `its_short_edge_collpase()`: merges the ends of short edges until few triangles are left.
pub(super) fn collapse(
    vertices: &[Point3],
    triangles: &[[u32; 3]],
    target: usize,
) -> Vec<Triangle> {
    let mut faces: Vec<u32> = (0..triangles.len() as u32).collect();
    // The vertex that each one was merged with.
    let mut merged: Vec<u32> = (0..vertices.len() as u32).collect();
    if faces.len() > target {
        let sharpness = sharpness(vertices, triangles);
        let mut neighbors = neighbors(vertices.len(), triangles);
        let mut removed = vec![false; triangles.len()];
        let mut random = Mt19937::new(SEED);
        let (mut ratio, mut edge) = (1_f32, 0.2_f32);
        while faces.len() > target {
            // Little progress nearly doubles the length.
            edge = (f64::from(edge) * (2. - f64::from(ratio))) as f32;
            random.shuffle(&mut faces);
            let mut left = faces.len() as i64 - target as i64;
            for &face in &faces {
                if removed[face as usize] {
                    continue;
                }
                let corners = triangles[face as usize];
                for i in 0..3 {
                    let mut keep = last(&mut merged, corners[i]);
                    let mut drop = last(&mut merged, corners[(i + 1) % 3]);
                    let along = sub(vertices[keep as usize], vertices[drop as usize]);
                    if dot(along, along) > edge * edge {
                        continue;
                    }
                    if sharpness[drop as usize] < sharpness[keep as usize] {
                        std::mem::swap(&mut keep, &mut drop);
                    }
                    merged[drop as usize] = merged[keep as usize];
                    let across = neighbors[face as usize][i];
                    remove(&mut neighbors, &mut removed, face as i32, across);
                    remove(&mut neighbors, &mut removed, across, face as i32);
                    left -= 2;
                    break;
                }
                if left <= 0 {
                    break;
                }
            }
            let before = faces.len();
            faces.retain(|&face| !removed[face as usize]);
            ratio = (before - faces.len()) as f32 / before as f32;
        }
    }
    let corners = faces.iter().map(|&face| triangles[face as usize].map(|v| last(&mut merged, v)));
    let kept = corners.filter(|[a, b, c]| a != b && b != c && c != a);
    kept.map(|corners| corners.map(|v| vertices[v as usize])).collect()
}

/// `get_final_index()`
fn last(merged: &mut [u32], vertex: u32) -> u32 {
    let mut end = vertex;
    while merged[end as usize] != end {
        end = merged[end as usize];
    }
    let mut at = vertex;
    while at != end {
        at = std::mem::replace(&mut merged[at as usize], end);
    }
    end
}

/// `remove_face()`: joins the two other neighbours. Studio never updates triangle 0.
fn remove(neighbors: &mut [[i32; 3]], removed: &mut [bool], face: i32, across: i32) {
    if face < 0 {
        return;
    }
    removed[face as usize] = true;
    let [x, y, z] = neighbors[face as usize];
    let a = if x != across { x } else { y };
    let b = if z != across { z } else { y };
    for (at, other) in [(a, b), (b, a)] {
        if at > 0
            && let Some(slot) = neighbors[at as usize].iter_mut().find(|n| **n == face)
        {
            *slot = other;
        }
    }
}

/// The smallest product of a vertex normal with the normals of the triangles around it.
fn sharpness(vertices: &[Point3], triangles: &[[u32; 3]]) -> Vec<f32> {
    let corners = |t: &[u32; 3]| t.map(|v| vertices[v as usize]);
    // `create_normals_nelson_weighted()`
    let mut normals = vec![([0_f32; 3], 0_f32); vertices.len()];
    for triangle in triangles {
        let [a, b, c] = corners(triangle);
        let normal = normalized(cross(sub(b, a), sub(c, a)));
        let [e0, e1, e2] = [sub(a, b), sub(b, c), sub(c, a)].map(norm);
        for (&vertex, weight) in triangle.iter().zip([e0 * e2, e0 * e1, e1 * e2]) {
            let (sum, weights) = &mut normals[vertex as usize];
            *sum = std::array::from_fn(|i| sum[i] + normal[i] * weight);
            *weights += weight;
        }
    }
    let mut out = vec![1_f32; vertices.len()];
    for triangle in triangles {
        let normal = face_normal(&corners(triangle));
        for &vertex in triangle {
            let (sum, weights) = normals[vertex as usize];
            let value = &mut out[vertex as usize];
            *value = value.min(dot(normal, sum.map(|v| v / weights)));
        }
    }
    out
}

/// `create_face_neighbors_index()`: the triangle over each edge, or `NONE`.
fn neighbors(vertices: usize, triangles: &[[u32; 3]]) -> Vec<[i32; 3]> {
    let mut starts = vec![0_usize; vertices + 1];
    for &vertex in triangles.as_flattened() {
        starts[vertex as usize + 1] += 1;
    }
    for i in 1..starts.len() {
        starts[i] += starts[i - 1];
    }
    let mut around = vec![0_u32; triangles.len() * 3];
    let mut next = starts.clone();
    for (face, triangle) in triangles.iter().enumerate() {
        for &vertex in triangle {
            around[next[vertex as usize]] = face as u32;
            next[vertex as usize] += 1;
        }
    }
    let mut out = vec![[NONE; 3]; triangles.len()];
    for (face, triangle) in triangles.iter().enumerate() {
        for edge in 0..3 {
            if out[face][edge] != NONE {
                continue;
            }
            let (from, to) = (triangle[edge], triangle[(edge + 1) % 3]);
            let faces = &around[starts[from as usize]..starts[from as usize + 1]];
            for other in faces.iter().map(|&other| other as usize).filter(|&other| other > face) {
                let corners = triangles[other];
                let Some(i) = corners.iter().position(|&v| v == to) else { continue };
                if corners[(i + 1) % 3] == from && out[other][i] == NONE {
                    out[face][edge] = other as i32;
                    out[other][i] = face as i32;
                    break;
                }
            }
        }
    }
    out
}

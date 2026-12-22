// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-21, of the STL import of Bambu Studio v02.09.02.62:
//! `src/admesh/{stlinit,connect,normals,util,shared}.cpp` and
//! `trianglemesh_repair_on_import` of `src/libslic3r/TriangleMesh.cpp`.
//! ADMesh is copyright (C) 1995, 1996 Anthony D. Martin and (C) 2013, 2014
//! its contributors, GPL-2.0-or-later. The changes for Slic3r, PrusaSlicer
//! and Bambu Studio are by Alessandro Ranellucci, Prusa Research and Bambu Lab.
//!
//! Hole filling is compiled out of Studio's import and is not ported.
//! `stl_verify_neighbors` only counts. It never changes the mesh.
use super::{IndexedMesh, dot, facet_normal, sub};
use crate::{StlError, Vec3};

const LABEL_SIZE: usize = 80;
const HEADER_SIZE: usize = LABEL_SIZE + 4;
const FACET_SIZE: usize = 50;
const MIN_FILE_SIZE: usize = 284;
/// The bytes after the header that tell text from binary.
const PROBE_SIZE: usize = 128;
const LINES_PER_FACET: usize = 7;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Facet {
    pub normal: Vec3,
    pub vertex: [Vec3; 3],
}

impl Facet {
    fn degenerate(&self) -> bool {
        let [a, b, c] = self.vertex;
        a == b || b == c || a == c
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Neighbors {
    /// The facet across the edge that starts at each vertex, or -1.
    pub neighbor: [i32; 3],
    /// That facet's vertex off the shared edge, plus 3 if both facets run
    /// along the edge in the same direction.
    pub which_vertex_not: [i32; 3],
}

impl Neighbors {
    const NONE: Self = Self {
        neighbor: [-1; 3],
        which_vertex_not: [-1; 3],
    };

    fn count(&self) -> usize {
        self.neighbor.iter().filter(|&&n| n != -1).count()
    }
}

/// `stl_stats`, without the counters that only `stl_fill_holes` changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ImportStats {
    pub number_of_facets: usize,
    pub min: Vec3,
    pub max: Vec3,
    pub size: Vec3,
    pub bounding_diameter: f32,
    pub shortest_edge: f32,
    pub volume: f32,
    pub connected_edges: i32,
    /// Facets with at least one, two and three neighbours.
    pub connected_facets: [i32; 3],
    /// Facets with one, two and three open edges before the repair.
    pub bad_edges: [i32; 3],
    pub original_num_facets: usize,
    pub edges_fixed: i32,
    pub degenerate_facets: i32,
    pub facets_removed: i32,
    pub facets_reversed: i32,
    pub backwards_edges: i32,
    pub normals_fixed: i32,
    pub number_of_parts: i32,
}

/// `stl_file`: unconnected facets with neighbour lists.
#[derive(Clone, Debug, Default)]
pub struct StlFile {
    pub facets: Vec<Facet>,
    pub neighbors: Vec<Neighbors>,
    pub stats: ImportStats,
}

impl StlFile {
    /// `stl_open`. A facet with a NaN coordinate stays behind as three equal
    /// zero vertices, which the repair then removes as degenerate.
    pub fn open(bytes: &[u8]) -> Result<Self, StlError> {
        let probe = bytes.get(HEADER_SIZE..HEADER_SIZE + PROBE_SIZE);
        let claimed = bytes
            .get(LABEL_SIZE..HEADER_SIZE)
            .map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
        let implied = HEADER_SIZE + claimed.saturating_mul(FACET_SIZE);
        let Some(probe) = probe else {
            // Studio calls all of these empty. Only the message differs.
            return Err(if bytes.starts_with(b"solid") || implied <= bytes.len() {
                StlError::Empty
            } else {
                StlError::Truncated {
                    expected: implied,
                    actual: bytes.len(),
                }
            });
        };
        if probe.iter().any(|&b| b > 127) || (claimed > 0 && implied == bytes.len()) {
            Self::read_binary(bytes)
        } else {
            Self::read_ascii(bytes)
        }
    }

    /// The facets of an in-memory mesh, as if read from a file whose stored
    /// normals follow the winding. Infinite facets go the way of NaN ones.
    pub fn from_soup(positions: &[Vec3]) -> Self {
        let facets = positions.as_chunks::<3>().0.iter().map(|&vertex| {
            let normal = normalized(facet_normal(&vertex));
            vertex
                .iter()
                .flatten()
                .all(|v| v.is_finite())
                .then_some(Facet { normal, vertex })
        });
        Self::collect(facets)
    }

    fn read_binary(bytes: &[u8]) -> Result<Self, StlError> {
        let (facets, rest) = bytes[HEADER_SIZE..].as_chunks::<FACET_SIZE>();
        if !rest.is_empty() || bytes.len() < MIN_FILE_SIZE {
            let whole = (bytes.len() - HEADER_SIZE).next_multiple_of(FACET_SIZE);
            return Err(StlError::Truncated {
                expected: (HEADER_SIZE + whole).max(MIN_FILE_SIZE),
                actual: bytes.len(),
            });
        }
        // The facet count of the header is ignored.
        Ok(Self::collect(facets.iter().map(|f| {
            let value = |i: usize| f32::from_le_bytes(f[4 * i..4 * i + 4].try_into().unwrap());
            let point = |i: usize| [value(3 * i), value(3 * i + 1), value(3 * i + 2)];
            Some(Facet {
                normal: point(0),
                vertex: [point(1), point(2), point(3)],
            })
        })))
    }

    fn read_ascii(bytes: &[u8]) -> Result<Self, StlError> {
        let mut lines = 1;
        let mut text = Scanner::new(bytes);
        while let Some(line) = text.line(99) {
            let line = line.split(|&b| b == 0).next().unwrap_or_default();
            lines += usize::from(
                line.len() > 4 && !line.starts_with(b"solid") && !line.starts_with(b"endsolid"),
            );
        }
        let mut text = Scanner::new(bytes);
        let facets = (0..lines / LINES_PER_FACET)
            .map(|_| text.facet().map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::collect(facets.into_iter()))
    }

    fn collect(facets: impl ExactSizeIterator<Item = Option<Facet>>) -> Self {
        let mut out = Self {
            facets: Vec::with_capacity(facets.len()),
            ..Self::default()
        };
        let s = &mut out.stats;
        s.volume = -1.;
        let mut first = true;
        for facet in facets {
            let facet = facet.filter(|f| !f.vertex.iter().flatten().any(|v| v.is_nan()));
            out.facets.push(facet.unwrap_or_default());
            let Some(Facet { vertex, .. }) = facet else {
                continue;
            };
            // stl_facet_stats
            if first {
                (s.min, s.max) = (vertex[0], vertex[0]);
                s.shortest_edge = max_difference(vertex[1], vertex[0]);
                first = false;
            }
            for v in vertex {
                for (i, v) in v.into_iter().enumerate() {
                    s.min[i] = if v < s.min[i] { v } else { s.min[i] };
                    s.max[i] = if s.max[i] < v { v } else { s.max[i] };
                }
            }
        }
        s.size = sub(s.max, s.min);
        s.bounding_diameter = dot(s.size, s.size).sqrt();
        s.number_of_facets = out.facets.len();
        s.original_num_facets = s.number_of_facets;
        out.neighbors = vec![Neighbors::NONE; out.facets.len()];
        out
    }

    /// `trianglemesh_repair_on_import`
    pub fn repair(&mut self) {
        if self.stats.number_of_facets == 0 {
            return;
        }
        self.check_facets_exact();
        let [one, two, three] = self.stats.connected_facets;
        self.stats.bad_edges = [
            two - three,
            one - two,
            self.stats.number_of_facets as i32 - one,
        ];
        let mut tolerance = self.stats.shortest_edge;
        let increment = self.stats.bounding_diameter / 10000.;
        for _ in 0..2 {
            if self.all_connected() {
                break;
            }
            self.check_facets_nearby(tolerance);
            tolerance += increment;
        }
        if !self.all_connected() {
            self.remove_unconnected_facets();
        }
        self.fix_normal_directions();
        for i in 0..self.stats.number_of_facets {
            self.check_normal_vector(i, true);
        }
        self.calculate_volume();
        self.verify_neighbors();
        // The repair may leave neighbour lists that disagree with the facets.
        if self.stats.number_of_facets > 0 && self.stats.degenerate_facets > 0 {
            self.check_facets_exact();
        }
    }

    fn all_connected(&self) -> bool {
        self.stats.connected_facets[2] >= self.stats.number_of_facets as i32
    }

    /// `stl_check_facets_exact`: removes degenerate facets and connects
    /// edges whose six coordinates are equal.
    fn check_facets_exact(&mut self) {
        self.stats.connected_edges = 0;
        self.stats.connected_facets = [0; 3];
        let mut i = 0;
        while i < self.stats.number_of_facets {
            if self.facets[i].degenerate() {
                self.stats.number_of_facets -= 1;
                self.facets[i] = self.facets[self.stats.number_of_facets];
                self.facets.pop();
                self.neighbors.pop();
                self.stats.facets_removed += 1;
                self.stats.degenerate_facets += 1;
            } else {
                i += 1;
            }
        }
        self.neighbors.fill(Neighbors::NONE);
        let mut table = EdgeTable::new(self.stats.number_of_facets);
        for i in 0..self.stats.number_of_facets {
            for j in 0..3 {
                let v = &self.facets[i].vertex;
                let (a, b) = (v[j], v[(j + 1) % 3]);
                self.stats.shortest_edge = min(max_difference(a, b), self.stats.shortest_edge);
                let edge = HashEdge::exact(i, j, a, b);
                if let Some(other) = table.insert(edge) {
                    self.record_neighbors(edge, other);
                }
            }
        }
    }

    /// `stl_check_facets_nearby`: connects open edges whose ends fall into
    /// the same grid cells, and moves their vertices together.
    fn check_facets_nearby(&mut self, tolerance: f32) {
        let mut table = EdgeTable::new(self.stats.number_of_facets);
        for i in 0..self.stats.number_of_facets {
            // Matches move vertices of this facet, but not its keys.
            let vertex = self.facets[i].vertex;
            for j in 0..3 {
                if self.neighbors[i].neighbor[j] != -1 {
                    continue;
                }
                let cell = |v: Vec3| -> [i32; 3] {
                    std::array::from_fn(|k| ((v[k] - self.stats.min[k]) / tolerance) as i32)
                };
                let Some(edge) = HashEdge::nearby(i, j, cell(vertex[j]), cell(vertex[(j + 1) % 3]))
                else {
                    continue;
                };
                if let Some(other) = table.insert(edge) {
                    self.match_neighbors_nearby(edge, other);
                }
            }
        }
    }

    fn record_neighbors(&mut self, a: HashEdge, b: HashEdge) {
        let flipped = if (a.which_edge < 3) == (b.which_edge < 3) {
            3
        } else {
            0
        };
        for (from, to) in [(a, b), (b, a)] {
            let n = &mut self.neighbors[from.facet];
            n.neighbor[from.which_edge % 3] = to.facet as i32;
            n.which_vertex_not[from.which_edge % 3] = ((to.which_edge + 2) % 3 + flipped) as i32;
        }
        self.stats.connected_edges += 2;
        for facet in [a.facet, b.facet] {
            self.stats.connected_facets[self.neighbors[facet].count() - 1] += 1;
        }
    }

    fn match_neighbors_nearby(&mut self, a: HashEdge, b: HashEdge) {
        self.record_neighbors(a, b);
        let ends = |edge: HashEdge| {
            let [from, to] = [edge.which_edge % 3, (edge.which_edge + 1) % 3];
            if edge.which_edge < 3 {
                [from, to]
            } else {
                [to, from]
            }
        };
        // Decide both moves before the first one changes any vertex.
        let moves: [_; 2] = std::array::from_fn(|k| {
            let (va, vb) = (ends(a)[k], ends(b)[k]);
            let (pa, pb) = (
                self.facets[a.facet].vertex[va],
                self.facets[b.facet].vertex[vb],
            );
            let around = &self.neighbors[a.facet].neighbor;
            if pa == pb {
                None
            } else if around[va] == -1 && around[(va + 2) % 3] == -1 {
                Some((a, va, pb))
            } else {
                Some((b, vb, pa))
            }
        });
        for (edge, vertex, to) in moves.into_iter().flatten() {
            let mut vnot = (edge.which_edge + 2) % 3;
            if (vnot + 2) % 3 == vertex {
                vnot += 3;
            }
            self.change_vertices(edge.facet, vnot, to);
        }
        self.stats.edges_fixed += 2;
    }

    fn change_vertices(&mut self, first: usize, mut vnot: usize, to: Vec3) {
        let mut facet = first;
        let mut direction = false;
        // Studio would loop forever once a state repeats.
        for _ in 0..12 * self.facets.len() {
            let (pivot, next) = turn(vnot, &mut direction);
            self.facets[facet].vertex[pivot] = to;
            let Neighbors {
                neighbor,
                which_vertex_not,
            } = self.neighbors[facet];
            if neighbor[next] == -1 || neighbor[next] as usize == first {
                break;
            }
            (facet, vnot) = (neighbor[next] as usize, which_vertex_not[next] as usize);
        }
    }

    /// `stl_remove_unconnected_facets`: collapses the facets that the nearby
    /// search flattened, then drops facets without any neighbour.
    fn remove_unconnected_facets(&mut self) {
        let mut i = 0;
        while i < self.stats.number_of_facets {
            if self.facets[i].degenerate() {
                self.remove_degenerate(i);
            } else {
                i += 1;
            }
        }
        if self.stats.connected_facets[0] < self.stats.number_of_facets as i32 {
            let mut i = 0;
            while i < self.stats.number_of_facets {
                if self.neighbors[i].count() == 0 {
                    self.remove_facet(i);
                } else {
                    i += 1;
                }
            }
        }
    }

    /// Counts a facet that is about to lose one neighbour.
    fn disconnect(&mut self, facet: i32) {
        if let Some(i) = self.neighbors[facet as usize].count().checked_sub(1) {
            self.stats.connected_facets[i] -= 1;
        }
    }

    fn remove_facet(&mut self, facet: usize) {
        self.stats.facets_removed += 1;
        for n in 0..self.neighbors[facet].count() {
            self.stats.connected_facets[n] -= 1;
        }
        self.stats.number_of_facets -= 1;
        let last = self.stats.number_of_facets;
        if facet < last {
            self.facets[facet] = self.facets[last];
            self.neighbors[facet] = self.neighbors[last];
            let moved = self.neighbors[facet];
            for i in 0..3 {
                if moved.neighbor[i] != -1 {
                    let edge = (moved.which_vertex_not[i] + 1) as usize % 3;
                    let back = &mut self.neighbors[moved.neighbor[i] as usize].neighbor[edge];
                    // Studio gives up here without shortening its arrays.
                    if *back != last as i32 {
                        return;
                    }
                    *back = facet as i32;
                }
            }
        }
        self.facets.pop();
        self.neighbors.pop();
    }

    fn remove_degenerate(&mut self, facet: usize) {
        let [a, b, c] = self.facets[facet].vertex;
        let around = self.neighbors[facet].neighbor;
        let collapse = if a == b {
            if b == c {
                // Prefer an edge without a neighbour.
                around[..2].iter().position(|&n| n == -1).unwrap_or(2)
            } else {
                0
            }
        } else if b == c {
            1
        } else {
            2
        };
        let edges = [(collapse + 1) % 3, (collapse + 2) % 3, collapse];
        let neighbor = edges.map(|e| around[e]);
        let mut vnot = edges.map(|e| self.neighbors[facet].which_vertex_not[e]);
        if neighbor[0] == -1 && neighbor[1] != -1 {
            self.disconnect(neighbor[1]);
        }
        if neighbor[1] == -1 && neighbor[0] != -1 {
            self.disconnect(neighbor[0]);
        }
        if neighbor[0] >= 0 && neighbor[1] >= 0 {
            // The two facets left and right now meet. Combine their flips.
            match (vnot[0] > 2, vnot[1] > 2) {
                (true, true) => {
                    vnot[0] -= 3;
                    vnot[1] -= 3;
                }
                (true, false) => vnot[1] += 3,
                (false, true) => vnot[0] += 3,
                (false, false) => {}
            }
        }
        for (this, other) in [(0, 1), (1, 0)] {
            if neighbor[this] >= 0 {
                let edge = (vnot[this] + 1) as usize % 3;
                let n = &mut self.neighbors[neighbor[this] as usize];
                n.neighbor[edge] = if neighbor[0] == neighbor[1] {
                    -1
                } else {
                    neighbor[other]
                };
                n.which_vertex_not[edge] = vnot[other];
            }
        }
        if neighbor[2] >= 0 {
            self.disconnect(neighbor[2]);
            self.neighbors[neighbor[2] as usize].neighbor[(vnot[2] + 1) as usize % 3] = -1;
        }
        self.remove_facet(facet);
    }

    fn reverse_facet(&mut self, facet: usize) {
        self.stats.facets_reversed += 1;
        let old = self.neighbors[facet];
        self.facets[facet].vertex.swap(0, 1);
        for (i, turn) in [3, 4, 2].into_iter().enumerate() {
            if old.neighbor[i] != -1 {
                let edge = (old.which_vertex_not[i] + 1) as usize % 3;
                let vnot = &mut self.neighbors[old.neighbor[i] as usize].which_vertex_not[edge];
                *vnot = (*vnot + turn) % 6;
            }
        }
        let n = &mut self.neighbors[facet];
        n.neighbor[1] = old.neighbor[2];
        n.neighbor[2] = old.neighbor[1];
        n.which_vertex_not[1] = old.which_vertex_not[2];
        n.which_vertex_not[2] = old.which_vertex_not[1];
        for vnot in &mut n.which_vertex_not {
            *vnot = (*vnot + 3) % 6;
        }
    }

    /// Compares the stored normal with the winding. True if they disagree.
    fn check_normal_vector(&mut self, facet: usize, fix: bool) -> bool {
        let f = &mut self.facets[facet];
        let normal = normalized(facet_normal(&f.vertex));
        let close = |n: Vec3| sub(normal, n).into_iter().all(|d| d.abs() < 0.001);
        if close(f.normal) {
            f.normal = normal;
            return false;
        }
        let stored = normalized(f.normal);
        if fix {
            f.normal = normal;
            self.stats.normals_fixed += 1;
        }
        !close(stored) && close(stored.map(|v| -v))
    }

    /// `stl_fix_normal_directions`: turns facets to agree with the first one
    /// of their part. A contradiction undoes every turn and ends the pass.
    fn fix_normal_directions(&mut self) {
        let count = self.stats.number_of_facets;
        if count == 0 {
            return;
        }
        let mut fixed = vec![false; count];
        let mut reversed = Vec::new();
        let mut pending = Vec::new();
        let mut first_unfixed = 0;
        let mut facet = 0;
        if self.check_normal_vector(0, false) {
            self.reverse_facet(0);
            reversed.push(0);
        }
        fixed[0] = true;
        let mut checked = 1;
        loop {
            for j in 0..3 {
                let next = self.neighbors[facet].neighbor[j];
                if next == -1 {
                    continue;
                }
                let next = next as usize;
                if self.neighbors[facet].which_vertex_not[j] > 2 {
                    if fixed[next] {
                        for id in reversed.into_iter().rev() {
                            self.reverse_facet(id);
                        }
                        return;
                    }
                    self.reverse_facet(next);
                    reversed.push(next);
                }
                if !fixed[next] {
                    pending.push(next);
                }
            }
            if let Some(next) = pending.pop() {
                facet = next;
            } else {
                self.stats.number_of_parts += 1;
                if checked >= count {
                    return;
                }
                while fixed[first_unfixed] {
                    first_unfixed += 1;
                }
                facet = first_unfixed;
                if self.check_normal_vector(facet, false) {
                    self.reverse_facet(facet);
                    reversed.push(facet);
                }
            }
            checked += usize::from(!fixed[facet]);
            fixed[facet] = true;
        }
    }

    /// `stl_calculate_volume`: turns all facets if the volume is negative.
    fn calculate_volume(&mut self) {
        let mut volume = 0_f32;
        if let Some(first) = self.facets.first() {
            let origin = first.vertex[0];
            for f in &self.facets[..self.stats.number_of_facets] {
                let height = dot(f.normal, sub(f.vertex[0], origin));
                volume += (area(&f.vertex) * height) / 3.;
            }
        }
        if volume < 0. {
            for i in 0..self.stats.number_of_facets {
                self.reverse_facet(i);
                self.facets[i].normal = normalized(facet_normal(&self.facets[i].vertex));
            }
            volume = -volume;
        }
        self.stats.volume = volume;
    }

    fn verify_neighbors(&mut self) {
        let edges = self.neighbors[..self.stats.number_of_facets].iter();
        self.stats.backwards_edges = edges
            .flat_map(|n| n.neighbor.into_iter().zip(n.which_vertex_not))
            .filter(|&(neighbor, vnot)| neighbor != -1 && vnot > 2)
            .count() as i32;
    }

    /// `stl_generate_shared_vertices`: one vertex per fan of connected
    /// facets, so parts that touch in a point or an edge stay apart.
    pub fn shared_vertices(&self) -> IndexedMesh {
        let count = self.stats.number_of_facets;
        let mut triangles = vec![[u32::MAX; 3]; count];
        let mut vertices = Vec::with_capacity(count / 2);
        let mut visited = vec![0_u32; count];
        let mut stamp = 0;
        for i in 0..count {
            for j in 0..3 {
                if triangles[i][j] != u32::MAX {
                    continue;
                }
                let id = vertices.len() as u32;
                vertices.push(self.facets[i].vertex[j]);
                stamp += 1;
                let (mut facet, mut vnot) = (i, (j + 2) % 3);
                let (mut direction, mut turned_back) = (false, false);
                loop {
                    let (pivot, next) = turn(vnot, &mut direction);
                    triangles[facet][pivot] = id;
                    visited[facet] = stamp;
                    let across = self.neighbors[facet].neighbor[next];
                    if across == -1 {
                        if turned_back {
                            break;
                        }
                        direction = true;
                        vnot = (j + 1) % 3;
                        turned_back = true;
                        facet = i;
                    } else if across as usize >= count || visited[across as usize] == stamp {
                        break;
                    } else {
                        vnot = self.neighbors[facet].which_vertex_not[next] as usize;
                        facet = across as usize;
                    }
                }
            }
        }
        IndexedMesh {
            vertices,
            triangles,
        }
    }
}

/// One step around a vertex: the corner of the facet at that vertex and the
/// edge to cross next. Crossing a flipped edge reverses the direction.
fn turn(vnot: usize, direction: &mut bool) -> (usize, usize) {
    let flipped = vnot > 2;
    let forward = *direction != flipped;
    if flipped {
        *direction = !*direction;
    }
    if forward {
        ((vnot + 2) % 3, (vnot + 2) % 3)
    } else {
        ((vnot + 1) % 3, vnot % 3)
    }
}

fn min(a: f32, b: f32) -> f32 {
    if b < a { b } else { a }
}

fn max_difference(a: Vec3, b: Vec3) -> f32 {
    let [x, y, z] = sub(a, b).map(f32::abs);
    let max = |a: f32, b: f32| if a < b { b } else { a };
    max(x, max(y, z))
}

/// `stl_normalize_vector`
fn normalized(v: Vec3) -> Vec3 {
    let [x, y, z] = v.map(|v| f64::from(v) * f64::from(v));
    let length = (x + (y + z)).sqrt();
    if length < 0.000000000001 {
        [0.; 3]
    } else {
        let scale = (1. / length) as f32;
        v.map(|v| v * scale)
    }
}

/// `get_area`
fn area(vertex: &[Vec3; 3]) -> f32 {
    let v = vertex.map(|p| p.map(f64::from));
    let cross: [[f64; 3]; 3] = std::array::from_fn(|i| {
        let (a, b) = (v[i], v[(i + 1) % 3]);
        let minor = |i: usize, j: usize| a[i].mul_add(b[j], -(a[j] * b[i]));
        [minor(1, 2), minor(2, 0), minor(0, 1)]
    });
    let sum = std::array::from_fn(|k| (cross[0][k] + cross[1][k] + cross[2][k]) as f32);
    0.5 * dot(normalized(facet_normal(vertex)), sum)
}

#[derive(Clone, Copy)]
struct HashEdge {
    key: [u32; 6],
    facet: usize,
    /// Plus 3 if the edge was stored backwards.
    which_edge: usize,
}

impl HashEdge {
    fn exact(facet: usize, edge: usize, a: Vec3, b: Vec3) -> Self {
        let lower = if a[0] != b[0] {
            a[0] < b[0]
        } else if a[1] != b[1] {
            a[1] < b[1]
        } else {
            a[2] < b[2]
        };
        // Negative zero equals positive zero.
        let bits = |v: f32| if v == 0. { 0 } else { v.to_bits() };
        Self::ordered(facet, edge, lower, a.map(bits), b.map(bits))
    }

    fn nearby(facet: usize, edge: usize, a: [i32; 3], b: [i32; 3]) -> Option<Self> {
        (a != b)
            .then(|| Self::ordered(facet, edge, a < b, a.map(|v| v as u32), b.map(|v| v as u32)))
    }

    fn ordered(facet: usize, edge: usize, lower: bool, a: [u32; 3], b: [u32; 3]) -> Self {
        let ([a, b, c], [d, e, f]) = if lower { (a, b) } else { (b, a) };
        Self {
            key: [a, b, c, d, e, f],
            facet,
            which_edge: if lower { edge } else { edge + 3 },
        }
    }
}

/// `HashTableEdges`. Chains keep insertion order, so an edge meets the
/// oldest unmatched one with the same key.
struct EdgeTable {
    heads: Vec<u32>,
    links: Vec<(HashEdge, u32)>,
}

impl EdgeTable {
    const END: u32 = u32::MAX;
    const PRIMES: [usize; 15] = [
        98317, 196613, 393241, 786433, 1572869, 3145739, 6291469, 12582917, 25165843, 50331653,
        100663319, 201326611, 402653189, 805306457, 1610612741,
    ];

    fn new(facets: usize) -> Self {
        let edges = (facets * 6).saturating_sub(1);
        let size = Self::PRIMES
            .into_iter()
            .find(|&p| p > edges)
            .unwrap_or(1610612741);
        Self {
            heads: vec![Self::END; size],
            links: Vec::with_capacity(facets * 3 / 2),
        }
    }

    /// Takes out the first equal edge of another facet, or stores `edge`.
    fn insert(&mut self, edge: HashEdge) -> Option<HashEdge> {
        let [a, b, c, d, e, f] = edge.key;
        let sum = |a: u32, b: u32, c: u32| a / 11 + b / 7 + c / 3;
        let head = (sum(a, b, c) ^ sum(d, e, f)) as usize % self.heads.len();
        let mut previous = Self::END;
        let mut at = self.heads[head];
        while at != Self::END {
            let (other, next) = self.links[at as usize];
            if other.facet != edge.facet && other.key == edge.key {
                *self.slot(head, previous) = next;
                return Some(other);
            }
            (previous, at) = (at, next);
        }
        let new = self.links.len() as u32;
        *self.slot(head, previous) = new;
        self.links.push((edge, Self::END));
        None
    }

    fn slot(&mut self, head: usize, previous: u32) -> &mut u32 {
        if previous == Self::END {
            &mut self.heads[head]
        } else {
            &mut self.links[previous as usize].1
        }
    }
}

/// The subset of C `stdio` that `stl_read` applies to a text file.
struct Scanner<'a> {
    text: &'a [u8],
    at: usize,
}

impl<'a> Scanner<'a> {
    fn new(text: &'a [u8]) -> Self {
        Self { text, at: 0 }
    }

    /// `fgets` with a buffer of `limit + 1` bytes.
    fn line(&mut self, limit: usize) -> Option<&'a [u8]> {
        let rest = &self.text[self.at..];
        let rest = &rest[..rest.len().min(limit)];
        let end = rest
            .iter()
            .position(|&b| b == b'\n')
            .map_or(rest.len(), |i| i + 1);
        self.at += end;
        (end > 0).then_some(&rest[..end])
    }

    fn space(&mut self) {
        while self.peek().is_some_and(is_space) {
            self.at += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    /// Literal text of a scan format. White space there matches any amount
    /// of it. The part before a mismatch stays consumed.
    fn literal(&mut self, format: &str) -> bool {
        for b in format.bytes() {
            if is_space(b) {
                self.space();
            } else if self.peek() == Some(b) {
                self.at += 1;
            } else {
                return false;
            }
        }
        true
    }

    /// `%31s`
    fn word(&mut self) -> Option<&'a [u8]> {
        self.space();
        let rest = &self.text[self.at..];
        let end = rest
            .iter()
            .take(31)
            .position(|&b| is_space(b))
            .unwrap_or(rest.len().min(31));
        self.at += end;
        (end > 0).then_some(&rest[..end])
    }

    /// `%f`
    fn float(&mut self) -> Option<f32> {
        self.space();
        let (value, length) = scan_float(&self.text[self.at..])?;
        self.at += length;
        Some(value)
    }

    fn vertex(&mut self) -> Option<Vec3> {
        if !self.literal(" vertex ") {
            return None;
        }
        Some([self.float()?, self.float()?, self.float()?])
    }

    /// The rest of a line that starts with `keyword`, ignoring what follows.
    fn keyword_line(&mut self, keyword: &[u8]) -> bool {
        self.space();
        self.line(2046).is_some_and(|line| {
            line.strip_prefix(keyword)
                .and_then(|rest| rest.first())
                .is_some_and(|b| b"\r\n \t".contains(b))
        })
    }

    fn facet(&mut self) -> Result<Facet, StlError> {
        // `solid` lines may repeat in the middle of a file.
        for keyword in [" endsolid", " solid"] {
            if self.literal(keyword) && self.peek().is_some_and(|b| b != b'\n') {
                while self.peek().is_some_and(|b| b != b'\n') {
                    self.at += 1;
                }
                self.space();
            }
        }
        let error = |s: &Self, message: &str| StlError::Syntax {
            line: 1 + s.text[..s.at].iter().filter(|&&b| b == b'\n').count(),
            message: message.into(),
        };
        if !self.literal(" facet normal ") {
            return Err(error(self, "expected a facet"));
        }
        let words = [self.word(), self.word(), self.word()];
        if words.contains(&None) || !self.literal(" outer loop") {
            return Err(error(self, "expected a normal and an outer loop"));
        }
        let mut vertex = [[0.; 3]; 3];
        for v in &mut vertex {
            *v = self.vertex().ok_or_else(|| {
                error(self, "a facet needs three vertices with three numbers each")
            })?;
        }
        if !self.keyword_line(b"endloop") || !self.keyword_line(b"endfacet") {
            return Err(error(self, "expected endloop and endfacet"));
        }
        // A mangled normal is ignored.
        let normal = words.map(|w| w.and_then(scan_float).map(|(v, _)| v));
        Ok(Facet {
            normal: if let [Some(x), Some(y), Some(z)] = normal {
                [x, y, z]
            } else {
                [0.; 3]
            },
            vertex,
        })
    }
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t'..=b'\r')
}

/// The longest prefix that `%f` accepts: a decimal or hexadecimal number,
/// `inf` or `nan`, correctly rounded as `strtof` does.
fn scan_float(text: &[u8]) -> Option<(f32, usize)> {
    let digits = |from: usize| {
        text[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let sign = usize::from(matches!(text.first(), Some(b'+' | b'-')));
    let word = |w: &str| {
        text.get(sign..sign + w.len())
            .is_some_and(|t| t.eq_ignore_ascii_case(w.as_bytes()))
    };
    for w in ["infinity", "inf", "nan"] {
        if word(w) {
            let value = if w == "nan" { f32::NAN } else { f32::INFINITY };
            let value = if text[0] == b'-' { -value } else { value };
            let mut end = sign + w.len();
            if w == "nan" && text.get(end) == Some(&b'(') {
                let payload = text[end + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
                    .count();
                if text.get(end + 1 + payload) == Some(&b')') {
                    end += payload + 2;
                }
            }
            return Some((value, end));
        }
    }
    if word("0x")
        && let Some((value, length)) = scan_hexadecimal(&text[sign + 2..])
    {
        let value = if text[0] == b'-' { -value } else { value };
        return Some((value, sign + 2 + length));
    }
    let whole = digits(sign);
    let mut end = sign + whole;
    let mut fraction = 0;
    if text.get(end) == Some(&b'.') {
        fraction = digits(end + 1);
        end += 1 + fraction;
    }
    if whole + fraction == 0 {
        return None;
    }
    if matches!(text.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(text.get(end + 1), Some(b'+' | b'-')));
        let exponent = text
            .get(end + 1 + sign..)
            .map_or(0, |_| digits(end + 1 + sign));
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    let number = std::str::from_utf8(&text[..end]).ok()?;
    Some((number.parse().ok()?, end))
}

/// The digits of a hexadecimal number after its `0x`.
fn scan_hexadecimal(text: &[u8]) -> Option<(f32, usize)> {
    // 52 leading bits, then one that is set if any later bit is. The product
    // below is then exact, and only the conversion to `f32` rounds.
    let [mut mantissa, mut exponent] = [0i64; 2];
    let [mut digits, mut end] = [0; 2];
    let mut fraction = false;
    for &b in text {
        if b == b'.' && !fraction {
            fraction = true;
        } else if let Some(digit) = char::from(b).to_digit(16) {
            digits += 1;
            if mantissa >> 48 == 0 {
                mantissa = mantissa << 4 | i64::from(digit);
            } else {
                mantissa |= i64::from(digit != 0);
                exponent += 4;
            }
            exponent -= 4 * i64::from(fraction);
        } else {
            break;
        }
        end += 1;
    }
    if digits == 0 {
        return None;
    }
    if matches!(text.get(end), Some(b'p' | b'P')) {
        let negative = text.get(end + 1) == Some(&b'-');
        let from = end + 1 + usize::from(matches!(text.get(end + 1), Some(b'+' | b'-')));
        let count = text[from.min(text.len())..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if count > 0 {
            end = from + count;
            let power = text[from..end]
                .iter()
                .fold(0i64, |sum, b| (sum * 10 + i64::from(b - b'0')).min(1 << 40));
            exponent += if negative { -power } else { power };
        }
    }
    let exponent = exponent.clamp(-900, 900) as i32;
    Some(((mantissa as f64 * 2f64.powi(exponent)) as f32, end))
}

#[cfg(test)]
mod tests {
    use super::scan_float;

    #[test]
    fn numbers_are_read_as_scanf_reads_them() {
        for (text, value, length) in [
            ("1.5e1x", 15., 5),
            ("1e+", 1., 1),
            ("0x1.8p1 ", 3., 7),
            ("-0X.8", -0.5, 5),
            ("0x1p", 1., 3),
            ("0xg", 0., 1),
            ("0x.p1", 0., 1),
            ("0x1.0000010000000000001p0", 1. + f32::EPSILON, 25),
            ("0x1.000001p0", 1., 12),
            ("0x1p-149", f32::from_bits(1), 8),
            ("0x1p-150", 0., 8),
            ("0x1.8p-150", f32::from_bits(1), 10),
            ("0x1p999999999999999999999", f32::INFINITY, 25),
            ("infinit", f32::INFINITY, 3),
        ] {
            assert_eq!(scan_float(text.as_bytes()), Some((value, length)), "{text}");
        }
        for (text, length) in [("nan(0x1f)2", 9), ("-NaN(a b)", 4), ("nan(", 3)] {
            let (value, end) = scan_float(text.as_bytes()).unwrap();
            assert!(value.is_nan() && end == length, "{text}");
        }
        for text in ["", "-", ".", "x1", "+.e1"] {
            assert_eq!(scan_float(text.as_bytes()), None, "{text}");
        }
    }
}

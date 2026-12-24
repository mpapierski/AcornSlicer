// SPDX-License-Identifier: AGPL-3.0-only
//! Small STL files that reach every repair and chaining step of the import.
//! `examples/oracle_dump.rs` writes them for the oracle, `studio.rs` checks
//! the port against what the oracle said.
use mesh::Vec3;

pub mod dump;

pub type Tri = [Vec3; 3];

/// A box with each face cut into `n` x `n` squares, facing out.
pub fn grid_box(lo: Vec3, hi: Vec3, n: usize) -> Vec<Tri> {
    let mut t = Vec::new();
    let at = |a: f32, b: f32, k: usize| a + (b - a) * k as f32 / n as f32;
    for (axis, u, v) in [(0, 1, 2), (1, 2, 0), (2, 0, 1)] {
        for (side, out) in [(lo[axis], false), (hi[axis], true)] {
            for (i, j) in (0..n * n).map(|k| (k / n, k % n)) {
                let p = |di: usize, dj: usize| {
                    let mut q = [0.; 3];
                    q[axis] = side;
                    q[u] = at(lo[u], hi[u], i + di);
                    q[v] = at(lo[v], hi[v], j + dj);
                    q
                };
                let (a, b, c, d) = (p(0, 0), p(1, 0), p(1, 1), p(0, 1));
                t.extend(if out {
                    [[a, b, c], [a, c, d]]
                } else {
                    [[a, c, b], [a, d, c]]
                });
            }
        }
    }
    t
}

pub fn turned(t: &[Tri]) -> Vec<Tri> {
    t.iter().map(|&[a, b, c]| [a, c, b]).collect()
}

fn without(t: Vec<Tri>, dropped: impl Fn(&Tri) -> bool) -> Vec<Tri> {
    t.into_iter().filter(|t| !dropped(t)).collect()
}

/// All corners have this coordinate.
fn on(axis: usize, value: f32) -> impl Fn(&Tri) -> bool {
    move |t| t.iter().all(|p| p[axis] == value)
}

fn moved(t: &[Tri], f: impl Fn(Vec3) -> Vec3) -> Vec<Tri> {
    t.iter().map(|t| t.map(&f)).collect()
}

fn unit_normal(&[a, b, c]: &Tri) -> Vec3 {
    let sub = |a: Vec3, b: Vec3| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let (u, v) = (sub(b, a), sub(c, a));
    let n = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if length > 0. {
        n.map(|v| v / length)
    } else {
        n
    }
}

/// Binary STL with the given stored normals.
fn binary(facets: impl IntoIterator<Item = (Vec3, Tri)>) -> Vec<u8> {
    let facets: Vec<_> = facets.into_iter().collect();
    let mut out = vec![0; 80];
    out.extend((facets.len() as u32).to_le_bytes());
    for (normal, corners) in facets {
        normal
            .iter()
            .chain(corners.iter().flatten())
            .for_each(|v| out.extend(v.to_le_bytes()));
        out.extend([0; 2]);
    }
    out
}

/// Binary STL whose stored normals follow the winding.
pub fn wound(t: &[Tri]) -> Vec<u8> {
    binary(t.iter().map(|t| (unit_normal(t), *t)))
}

fn ascii(t: &[Tri], newline: &str, normal: &str) -> Vec<u8> {
    let mut out = format!("solid a name with spaces{newline}");
    for (i, t) in t.iter().enumerate() {
        if i == 4 {
            out += &format!("endsolid{newline}solid second{newline}");
        }
        out += &format!("  facet normal {normal}{newline}    outer loop{newline}");
        for [x, y, z] in t {
            out += &format!("      vertex {x:e} {y:.6} {z}{newline}");
        }
        out += &format!("    endloop{newline}  endfacet trailing words{newline}");
    }
    (out + "endsolid" + newline).into()
}

pub fn cases() -> Vec<(&'static str, Vec<u8>)> {
    const CUBE: [Vec3; 2] = [[0.; 3], [10.; 3]];
    let cube = grid_box(CUBE[0], CUBE[1], 1);
    let fine = grid_box(CUBE[0], CUBE[1], 2);
    let beside = grid_box([10., 0., 0.], [20., 10., 10.], 1);
    let diagonal = grid_box([10., 10., 0.], [20., 20., 10.], 1);
    let void = turned(&grid_box([2.; 3], [8.; 3], 1));
    let turn = |c: f32, s: f32| {
        move |p: Vec3| [p[0] * c - p[1] * s + 3.7, p[0] * s + p[1] * c - 1.3, p[2]]
    };
    // The +x face is cut finer than the faces around it.
    let junctions = [
        without(cube.clone(), on(0, 10.)),
        without(fine.clone(), |t| !on(0, 10.)(t)),
    ]
    .concat();
    let slit = |gap: f32| {
        // A wall that stops short of the corner at (10, 10).
        moved(
            &without(fine.clone(), |t| {
                on(0, 10.)(t) && t.iter().any(|p| p[1] == 10.)
            }),
            |p| {
                if p[0] == 10. && p[1] == 5. {
                    [10., 10. - gap, p[2]]
                } else {
                    p
                }
            },
        )
    };
    let one = |t: &[Tri], i: usize| {
        let mut t = t.to_vec();
        t[i].swap(0, 1);
        t
    };
    // Five quads around an axis, the last glued on with a half turn.
    let moebius: Vec<Tri> = (0..5)
        .flat_map(|i| {
            let at = |i: usize, side: f32| {
                // Cosine and sine of i and i/2 fifths of a turn.
                let (c, s, half_c, half_s) = [
                    (1., 0., 1., 0.),
                    (0.309017, 0.9510565, 0.809017, 0.58778524),
                    (-0.809017, 0.58778524, 0.309017, 0.9510565),
                    (-0.809017, -0.58778524, -0.309017, 0.9510565),
                    (0.309017, -0.9510565, -0.809017, 0.58778524),
                    (1., 0., -1., 0.),
                ][i];
                let (r, z) = (10. + side * half_c, side * half_s);
                [r * c, r * s, z]
            };
            let (a, b, c, d) = (at(i, -1.), at(i, 1.), at(i + 1, 1.), at(i + 1, -1.));
            [[a, b, c], [a, c, d]]
        })
        .collect();
    let mut nan = cube.clone();
    nan.insert(3, [[f32::NAN, 1., 2.], [0.; 3], [1.; 3]]);
    let mut degenerate = cube.clone();
    degenerate.insert(0, [[1.; 3], [1.; 3], [5., 6., 7.]]);
    degenerate.push([[-0., 0., 0.], [0., -0., 0.], [0., 0., -0.]]);
    let mut named = wound(&cube);
    named[..12].copy_from_slice(b"solid binary");
    let plain = moved(&cube, |p| p.map(|v| if v == 0. { 2. } else { 3. }));
    let bow = [[-3., 0., 0.], [13., 0., 0.], [5., 0., 14.]];
    vec![
        ("cube", wound(&cube)),
        (
            "cube cut finely",
            wound(&grid_box([0.1, -7.3, 4.2], [12.9, 3.3, 11.1], 5)),
        ),
        (
            "four facets on one edge",
            wound(&[cube.clone(), diagonal.clone()].concat()),
        ),
        (
            "cubes with a shared membrane",
            wound(&[cube.clone(), beside.clone()].concat()),
        ),
        (
            "membrane once",
            wound(&[without(cube.clone(), on(0, 10.)), beside.clone()].concat()),
        ),
        (
            "stored twice",
            wound(&[cube.clone(), cube.clone()].concat()),
        ),
        (
            "stored three times",
            wound(&[cube.clone(), cube.clone(), cube.clone()].concat()),
        ),
        (
            "both windings",
            wound(&[cube.clone(), turned(&cube)].concat()),
        ),
        (
            "nearby vertices",
            wound(
                &[
                    moved(&without(fine.clone(), |t| !on(0, 10.)(t)), |p| {
                        [p[0], p[1] + 2e-4, p[2] - 1e-4]
                    }),
                    without(fine.clone(), on(0, 10.)),
                ]
                .concat(),
            ),
        ),
        (
            "short edges that collapse",
            wound(
                &[
                    fine.clone(),
                    vec![
                        [[0., 0., 10.], [0.002, 0., 10.], [0., 0.002, 10.]],
                        [[10.001, 5., 5.], [10., 5., 5.], [10., 5.001, 5.]],
                    ],
                ]
                .concat(),
            ),
        ),
        (
            "detached facet",
            wound(
                &[
                    vec![bow],
                    cube.clone(),
                    vec![bow.map(|p| [p[0], p[1] + 30., p[2]])],
                ]
                .concat(),
            ),
        ),
        ("turned inside out", wound(&turned(&cube))),
        (
            "turned, but with outward normals",
            binary(cube.iter().map(|t| (unit_normal(t), [t[0], t[2], t[1]]))),
        ),
        ("first facet turned", wound(&one(&cube, 0))),
        ("one facet turned", wound(&one(&cube, 7))),
        ("zero normals", binary(cube.iter().map(|t| ([0.; 3], *t)))),
        (
            "normals of any length",
            binary(
                one(&cube, 5)
                    .iter()
                    .map(|t| (unit_normal(t).map(|v| v * -7.), *t)),
            ),
        ),
        (
            "nan normals",
            binary(cube.iter().map(|t| ([f32::NAN; 3], *t))),
        ),
        (
            "part turned",
            wound(&[turned(&cube), grid_box([20., 0., 0.], [40., 20., 10.], 1)].concat()),
        ),
        ("hollow", wound(&[fine.clone(), void.clone()].concat())),
        (
            "hollow inside out",
            wound(&turned(&[fine.clone(), void].concat())),
        ),
        ("moebius band", wound(&moebius)),
        (
            "moebius band and a cube",
            wound(&[cube.clone(), moebius].concat()),
        ),
        ("open box", wound(&without(fine.clone(), on(2, 10.)))),
        ("missing wall", wound(&without(fine.clone(), on(0, 10.)))),
        (
            "missing facet",
            wound(&without(cube.clone(), |t| *t == cube[3])),
        ),
        (
            "missing facet in a fine wall",
            wound(&without(grid_box(CUBE[0], CUBE[1], 6), |t| {
                *t == grid_box(CUBE[0], CUBE[1], 6)[80]
            })),
        ),
        ("narrow slit", wound(&slit(1.9))),
        ("wide slit", wound(&slit(2.1))),
        (
            "walls only",
            wound(&without(cube.clone(), |t| on(2, 0.)(t) || on(2, 10.)(t))),
        ),
        (
            "two walls",
            wound(&without(fine.clone(), |t| !on(0, 10.)(t) && !on(1, 0.)(t))),
        ),
        ("two walls, one turned", {
            let [a, b] = [on(0, 10.), on(1, 0.)].map(|on| without(fine.clone(), |t| !on(t)));
            wound(&[moved(&a, |p| [p[0] + 0.5, p[1], p[2]]), turned(&b)].concat())
        }),
        ("unconnected walls", {
            let wall = |axis, value| without(fine.clone(), |t| !on(axis, value)(t));
            let walls = [
                wall(0, 0.),
                turned(&wall(0, 10.)),
                moved(&wall(1, 0.), |p| [p[0], p[1] - 0.3, p[2]]),
                wall(1, 10.),
            ];
            wound(&walls.concat())
        }),
        ("t junctions", wound(&junctions)),
        (
            "t junctions turned by 30 degrees",
            wound(&moved(&junctions, turn(0.8660254, 0.5))),
        ),
        (
            "t junctions turned by 47.3 degrees",
            wound(&moved(&junctions, turn(0.67815965, 0.7349146))),
        ),
        (
            "fin",
            wound(
                &[
                    cube.clone(),
                    vec![[[10., 10., 0.], [15., 15., 0.], [10., 10., 10.]]],
                ]
                .concat(),
            ),
        ),
        (
            "overlapping",
            wound(&[cube.clone(), grid_box([5., 5., -3.], [15., 15., 20.], 2)].concat()),
        ),
        ("nan facet", wound(&nan)),
        ("degenerate facets", wound(&degenerate)),
        ("nothing but degenerate facets", wound(&[[[1.; 3]; 3]; 4])),
        ("solid in a binary header", named),
        (
            "binary without high bytes",
            binary(plain.iter().map(|t| ([0.; 3], *t))),
        ),
        ("ascii", ascii(&cube, "\n", "0 0 0")),
        (
            "ascii with crlf",
            ascii(&one(&fine, 9), "\r\n", "1e0 -.5 +2.E-1"),
        ),
        (
            "ascii with mangled normals",
            ascii(&junctions, "\n", "-nan(ind) 1.#QNAN x"),
        ),
        ("broken ascii", {
            let mut text = ascii(&cube, "\n", "0 0 1");
            let at = text.windows(7).rposition(|w| w == b"endloop").unwrap();
            text[at] = b'x';
            text
        }),
        ("a byte too many", [wound(&cube), vec![0]].concat()),
        ("too short", b"solid nothing\nendsolid\n".into()),
    ]
}

/// A small linear congruential generator, so that failures can be repeated.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x1234_5678_9abc_def1)
    }

    pub fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n
    }
}

/// Boxes on a coarse grid with random damage.
pub fn random(seed: u64) -> Vec<u8> {
    let mut r = Random::new(seed);
    let mut t = Vec::new();
    for _ in 0..1 + r.below(4) {
        let lo: Vec3 = std::array::from_fn(|_| r.below(6) as f32 * 2.5);
        let hi = lo.map(|v| v + [1., 2.5, 2.5, 5., 7.5][r.below(5)]);
        let part = grid_box(lo, hi, 1 + r.below(3));
        t.extend(if r.below(4) == 0 { turned(&part) } else { part });
    }
    let damage = r.below(5);
    let jitter = [0., 0., 1e-6, 1e-4, 0.01, 0.3][r.below(6)];
    for i in 0..t.len() {
        if i >= t.len() {
            break;
        }
        match r.below(200) {
            n if n < damage => t[i].swap(0, 1),
            n if n < 2 * damage => t.push(t[i]),
            n if n < 3 * damage => drop(t.swap_remove(i)),
            n if n < 4 * damage => {
                let corner = r.below(3);
                t[i][corner] = t[i][(corner + 1) % 3];
            }
            n if n < 7 * damage => {
                let corner = r.below(3);
                t[i][corner][r.below(3)] += jitter * (r.below(5) as f32 - 2.);
            }
            _ => {}
        }
    }
    if r.below(2) == 0 {
        for i in (1..t.len()).rev() {
            let j = r.below(i + 1);
            t.swap(i, j);
        }
    }
    if r.below(3) == 0 {
        // In double precision, as the single one gives another part with another libm.
        let (s, c) = f64::from((r.below(360) as f32).to_radians()).sin_cos();
        let (s, c) = (s as f32, c as f32);
        t = moved(&t, |[x, y, z]| {
            [x * c - y * s, x * s + y * c, z * 0.97 + x * 0.1]
        });
    }
    let style = r.below(4);
    let facets: Vec<_> = t
        .iter()
        .map(|t| {
            let normal = unit_normal(t);
            let sign = if r.below(20) == 0 { -1. } else { 1. };
            (
                if style == 0 {
                    [0.; 3]
                } else {
                    normal.map(|v| v * sign)
                },
                *t,
            )
        })
        .collect();
    binary(facets)
}

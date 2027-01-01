// SPDX-License-Identifier: AGPL-3.0-only
//! What is printed is the whole part: no gaps, no line twice and nothing beside it. Bambu Studio
//! writes the same listings for the parts here, also with their walls and densities.
use super::blocks;
use super::prints::{plan_for_x1_carbon, standard, x1_carbon};
use mesh::{ObjectId, Plate};
use rayon::prelude::*;
use slicer::{
    Density, Fill, MoveKind, OptionKey, Overrides, Planning, PrintOptions, Report, Sequence, Slicer,
    Strength, WarningKind,
};
use std::collections::BTreeSet;
use std::f64::consts::FRAC_PI_2;
use std::sync::atomic::AtomicBool;

type Point = [f64; 2];
type Boxes = [[[f32; 3]; 2]];

/// Around a hole.
const FRAME: &Boxes = &[
    [[0., 0., 0.], [24., 6., 3.]],
    [[0., 14., 0.], [24., 20., 3.]],
    [[0., 6., 0.], [8., 14., 3.]],
    [[16., 6., 0.], [24., 14., 3.]],
];

const STEPS: &Boxes =
    &[[[0.; 3], [24., 16., 2.]], [[0., 0., 2.], [17., 16., 4.]], [[0., 0., 4.], [10., 16., 6.]]];

/// Closed on all sides.
const CAVITY: &Boxes = &[
    [[0.; 3], [20., 16., 2.]],
    [[0., 0., 2.], [6., 16., 4.]],
    [[14., 0., 2.], [20., 16., 4.]],
    [[6., 0., 2.], [14., 5., 4.]],
    [[6., 11., 2.], [14., 16., 4.]],
    [[0., 0., 4.], [20., 16., 6.]],
];

const LAYER: f32 = 0.2;

fn slice(plate: &Plate, strength: Strength, planning: Planning) -> Report {
    let engine = Slicer::default();
    let plan = plan_for_x1_carbon(&engine, plate, strength, LAYER, planning);
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

fn with(walls: u8, density: u8) -> Strength {
    Strength { walls, density: Density::new(density).unwrap(), ..standard() }
}

struct Line {
    /// In the coordinates of the part, in mm.
    ends: [Point; 2],
    width: f64,
    kind: MoveKind,
    /// The same for all lines up to the next travel.
    path: usize,
    /// In mm³.
    plastic: f64,
}

/// Those of each layer of the first object.
fn lines(r: &Report, plate: &Plate) -> Vec<Vec<Line>> {
    let object = &plate.objects()[0];
    let at = |p: [i64; 3]| [0, 1].map(|i| p[i] as f64 / 1000. - object.offset[i]);
    let mut layers: Vec<_> = r.layers.iter().map(|_| Vec::new()).collect();
    let mut path = 0;
    for ((from, m), deposit) in r.machine.print.segments().zip(&r.machine.extrusion.deposits) {
        path += usize::from(m.kind == MoveKind::Travel);
        if m.kind != MoveKind::Travel && m.object == object.id {
            let width = m.width_um as f64 / 1000.;
            let ends = [at(from), at(m.to)];
            layers[m.layer.0].push(Line { ends, width, kind: m.kind, path, plastic: deposit.volume_mm3 });
        }
    }
    layers
}

fn distance(p: Point, [a, b]: [Point; 2]) -> f64 {
    let [along, to] = [b, p].map(|q| [q[0] - a[0], q[1] - a[1]]);
    let square = along[0] * along[0] + along[1] * along[1];
    let t = ((to[0] * along[0] + to[1] * along[1]) / square.max(1e-12)).clamp(0., 1.);
    (to[0] - t * along[0]).hypot(to[1] - t * along[1])
}

/// Whether a part has something in the middle of a layer.
fn has(boxes: &Boxes, p: Point, layer: usize) -> bool {
    let z = (layer as f32 + 0.5) * LAYER;
    let within = |[low, high]: &[[f32; 3]; 2]| {
        // To the next micrometre, as paths are rounded.
        (0..2).all(|i| f64::from(low[i]) < p[i] + 0.001 && p[i] - 0.001 < f64::from(high[i]))
            && (low[2]..high[2]).contains(&z)
    };
    boxes.iter().any(within)
}

/// Shells are five layers thick at the top and three at the bottom.
fn is_solid(boxes: &Boxes, p: Point, layer: usize) -> bool {
    (1..5).any(|up| !has(boxes, p, layer + up)) || (1..3).any(|down| layer < down || !has(boxes, p, layer - down))
}

#[test]
fn a_part_has_no_gaps_and_no_line_twice() {
    // One layer after the other begins farther to the right and ends there.
    let slope: Vec<_> = (0..15)
        .map(|i| [[0.5 * i as f32, 0., LAYER * i as f32], [14. + 0.5 * i as f32, 12., LAYER * (i + 1) as f32]])
        .collect();
    for (name, boxes) in [("frame", FRAME), ("steps", STEPS), ("cavity", CAVITY), ("slope", &slope[..])] {
        let plate = blocks(boxes);
        for (walls, density) in [0, 1, 2].into_iter().flat_map(|walls| [100, 15, 0].map(|d| (walls, d))) {
            let r = slice(&plate, with(walls, density), Planning { elephant_foot_um: 0, ..x1_carbon() });
            lines(&r, &plate).par_iter().enumerate().for_each(|(layer, lines)| {
                let what = format!("{name}, {walls} walls, {density}%, layer {layer}");
                let (mut cells, mut empty, mut twice) = (0_u32, 0, 0);
                // Fifths of a millimetre, from the middle of the first.
                for p in (0..120).flat_map(|x| (0..100).map(move |y| [x, y].map(|i| 0.1 + 0.2 * f64::from(i)))) {
                    if !has(boxes, p, layer) {
                        continue;
                    }
                    cells += 1;
                    let near = || lines.iter().any(|line| distance(p, line.ends) < line.width);
                    let full = density == 100 || is_solid(boxes, p, layer);
                    empty += u32::from(full && !near());
                    let here: Vec<_> = (0..lines.len()).filter(|&i| distance(p, lines[i].ends) < 0.1).collect();
                    // Neighbours in a path share a corner.
                    let apart = |a: usize, b: usize| lines[a].path != lines[b].path || b > a + 1;
                    twice += u32::from(here.iter().any(|&a| here.iter().any(|&b| b > a && apart(a, b))));
                }
                // Studio can leave strips between areas, but none for another line. Without walls it
                // can miss a corner.
                let corners = if walls == 0 { 4 } else { 0 };
                assert!(empty <= corners, "{what}: no line near {empty} of {cells} places");
                // It also puts some lines on others where areas end, for example along a side of the hole.
                assert!(twice * 50 <= cells, "{what}: two lines at {twice} of {cells} places");
                // With all that, its listings of these parts have 90 to 101% of a full layer.
                let plastic: f64 = lines.iter().map(|line| line.plastic).sum();
                let share = plastic / (0.2 * 0.2 * f64::from(cells) * f64::from(LAYER));
                assert!(density < 100 || (0.89..1.02).contains(&share), "{what}: {share} of a full layer");
                // Without walls the middle of the lines goes up to the edge. Walls over air are wider
                // than the external walls in whose place they are.
                let beside = |line: &Line| if walls == 0 { 0. } else { line.width.min(0.42) / 2. - 0.01 };
                for (line, step) in lines.iter().flat_map(|line| (0..=8).map(move |step| (line, step))) {
                    let on = [0, 1].map(|i| {
                        let t = f64::from(step) / 8.;
                        line.ends[0][i] * (1. - t) + line.ends[1][i] * t
                    });
                    for (sin, cos) in (0..4).map(|turn| (f64::from(turn) * FRAC_PI_2).sin_cos()) {
                        let edge = [on[0] + cos * beside(line), on[1] + sin * beside(line)];
                        assert!(has(boxes, edge, layer), "{what}: {:?} at {edge:?}", line.kind);
                    }
                }
            });
        }
    }
}

/// `top_shell_layers`, `top_shell_thickness`, their counterparts at the bottom and the density, and
/// what they make of 15 layers.
#[test]
fn solid_layers_are_those_of_the_settings() {
    let plate = blocks(&[[[0.; 3], [20., 16., 3.]]]);
    for (density, top, bottom) in [
        // Layers, thickness in µm, and how many layers of 0.2 mm that takes.
        (15, (5, 1000, 5), (3, 0, 3)),
        (15, (2, 1000, 5), (1, 600, 3)),
        (15, (2, 0, 2), (1, 0, 1)),
        (15, (1, 0, 1), (4, 600, 4)),
        // No layers are none, however thick they should be.
        (15, (0, 1000, 0), (3, 0, 3)),
        (15, (3, 0, 3), (0, 1000, 0)),
        (15, (0, 0, 0), (0, 0, 0)),
        (100, (2, 0, 2), (2, 0, 2)),
        (0, (2, 0, 2), (2, 0, 2)),
        (0, (0, 0, 0), (0, 0, 0)),
    ] {
        let planning =
            Planning { top_shell_thickness_um: top.1, bottom_shell_thickness_um: bottom.1, ..x1_carbon() };
        let strength = Strength { top_layers: top.0, bottom_layers: bottom.0, ..with(2, density) };
        let r = slice(&plate, strength, planning);
        for (layer, lines) in lines(&r, &plate).iter().enumerate() {
            let kinds: BTreeSet<_> = [Fill::Bottom, Fill::Top, Fill::Solid, Fill::Sparse, Fill::InternalBridge]
                .into_iter()
                .filter(|&fill| lines.iter().any(|line| line.kind == MoveKind::Line(fill)))
                .map(|fill| format!("{fill:?}"))
                .collect();
            let above = 15 - layer;
            let expected = match () {
                () if layer < bottom.2 => Some(if layer == 0 { "Bottom" } else { "Solid" }),
                () if above == 1 && top.2 > 0 => Some("Top"),
                // The first internal solid layer over infill with gaps, or over nothing.
                () if above == top.2 && density < 100 => Some("InternalBridge"),
                () if above <= top.2 => Some("Solid"),
                () => (density > 0).then_some("Sparse"),
            };
            let expected: BTreeSet<_> = expected.map(str::to_owned).into_iter().collect();
            assert_eq!(kinds, expected, "{density}%, {top:?} and {bottom:?}, layer {layer}");
        }
    }
}

/// Two slabs over gaps of 10 mm, one from left to right and one from front to back.
#[test]
fn bridges_go_from_bank_to_bank_of_their_own_gap() {
    let plate = blocks(&[
        [[0.; 3], [5., 12., 2.]],
        [[15., 0., 0.], [20., 12., 2.]],
        [[0., 0., 2.], [20., 12., 4.]],
        [[30., 0., 0.], [42., 5., 2.]],
        [[30., 15., 0.], [42., 20., 2.]],
        [[30., 0., 2.], [42., 20., 4.]],
    ]);
    let r = slice(&plate, standard(), x1_carbon());
    assert!(r.machine.validation.warnings.is_empty(), "{:?}", r.machine.validation.warnings);
    let mut across = [0; 2];
    for (layer, lines) in lines(&r, &plate).iter().enumerate() {
        for line in lines.iter().filter(|line| line.kind == MoveKind::Line(Fill::Bridge)) {
            // The first layer above the piers.
            assert_eq!(layer, 10);
            let slab = usize::from(line.ends[0][0] > 25.);
            let [along, side] = [slab, 1 - slab].map(|axis| line.ends.map(|end| end[axis]));
            let [from, to] = [along[0].min(along[1]), along[0].max(along[1])];
            if to - from > 5. {
                assert!(from < 5. && to > 15. && (side[0] - side[1]).abs() < 0.002, "{:?}", line.ends);
                across[slab] += 1;
            } else {
                assert!(to < 5. || from > 15., "{:?} turns over the gap", line.ends);
            }
        }
    }
    // Four walls leave about 10.3 mm of each slab to lines of 0.42 mm.
    assert!(across.iter().all(|&rows| rows > 24), "{across:?}");
}

/// A bridge in one object does not lie on another one, and the warning has the right name.
#[test]
fn a_bridge_without_a_bank_is_found_in_its_object() {
    let mut plate = blocks(CAVITY);
    let first = plate.objects()[0].id;
    let second = plate.duplicate(first).unwrap();
    // Both at the same place.
    plate.get_mut(second).unwrap().offset = plate.get(first).unwrap().offset;
    let engine = Slicer::default();
    let warned = |own: &[(ObjectId, Overrides)], sequence| {
        let own = own.iter().copied().collect();
        let planning = Planning { sequence, ..x1_carbon() };
        let plan = engine.plan_with(&plate, Default::default(), standard(), &own, planning);
        let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
        let moves = &r.run.output(&r.plan.landings).unwrap().unsupported_moves;
        let warnings = r.machine.validation.warnings.iter().filter(|w| w.kind == WarningKind::UnsupportedBridge);
        warnings
            .map(|warning| {
                let own: Vec<_> = moves.iter().filter(|&&i| r.machine.print.moves[i].object == warning.object).collect();
                assert_eq!((warning.occurrences, warning.first_move), (own.len(), own.first().map(|&&i| i)));
                let bridge = r.machine.print.moves[warning.first_move.unwrap()].kind;
                assert!([Fill::Bridge, Fill::InternalBridge].map(MoveKind::Line).contains(&bridge), "{bridge:?}");
                warning.object
            })
            .collect::<Vec<_>>()
    };
    // Without walls the lines over the sparse infill end in the air.
    let [full, bare] = [(2, 100), (0, 15)].map(|(walls, density)| Overrides {
        walls: Some(walls),
        density: Density::new(density),
        ..Default::default()
    });
    for sequence in [Sequence::ByLayer, Sequence::ByObject] {
        assert_eq!(warned(&[(first, full), (second, full)], sequence), []);
        assert_eq!(warned(&[(first, full), (second, bare)], sequence), [second]);
        assert_eq!(warned(&[(first, bare), (second, full)], sequence), [first]);
    }
}

/// A frame, a post in its hole and two towers.
#[test]
fn each_island_of_a_layer_is_printed_in_one_visit() {
    let others = [
        [[10., 8., 0.], [14., 12., 3.]],
        [[30., 0., 0.], [36., 6., 3.]],
        [[30., 12., 0.], [38., 20., 3.]],
    ];
    let plate = blocks(&[FRAME, &others].concat());
    let r = slice(&plate, standard(), x1_carbon());
    for (layer, lines) in lines(&r, &plate).iter().enumerate() {
        let island = |line: &Line| others.iter().position(|own| has(&[*own], line.ends[1], layer));
        let paths = lines.iter().filter(|line| line.kind != MoveKind::Line(Fill::Brim));
        let mut visits: Vec<_> = paths.map(|line| (island(line), line.kind.is_fill())).collect();
        visits.dedup();
        // Walls first and then infill.
        assert!(visits.chunks(2).all(|own| own[0].0 == own[1].0 && !own[0].1 && own[1].1), "{layer}: {visits:?}");
        assert_eq!(visits.iter().collect::<BTreeSet<_>>().len(), 2 * 4, "{layer}: {visits:?}");
        assert_eq!(visits.len(), 2 * 4, "{layer}: {visits:?}");
    }
}

/// Ribs of 0.3 to 2 mm stand on a slab. The numbers are those of Studio's listing.
#[test]
fn narrow_ribs_have_loops_thin_lines_and_gaps() {
    let ribs = [(8., 0.3), (5., 0.55), (20., 0.55), (20., 1.4), (20., 1.6), (20., 2.)];
    let mut boxes = vec![[[-12., -14., 0.], [12., 14., 1.2]]];
    boxes.extend(ribs.iter().enumerate().map(|(i, &(length, width)): (_, &(f32, f32))| {
        let y = (i as f32 - 2.5) * 4.5;
        [[-length / 2., y - width / 2., 1.2], [length / 2., y + width / 2., 4.2]]
    }));
    let plate = blocks(&boxes);
    // The place, half of the length and the width of each line in the middle of a rib, in µm.
    let gaps = [(Fill::Gap, 2250, 9594, 631), (Fill::Gap, 11250, 9194, 432)];
    let thin = [(-11250, 4000, 343), (-6750, 2500, 593), (-2250, 10000, 593)];
    let thin = thin.map(|(y, half, width)| (Fill::ThinWall, y, half, width));
    for (key, value, loops, expected) in [
        (OptionKey::ThinWalls, 0., 7, gaps.to_vec()),
        (OptionKey::ThinWalls, 1., 5, [&thin[..], &gaps].concat()),
        // The second gap is 18.4 mm long.
        (OptionKey::GapFilter, 19., 7, gaps[..1].to_vec()),
    ] {
        let mut o = PrintOptions { planning: x1_carbon(), strength: standard(), ..Default::default() };
        key.set(&mut o, value);
        let lines = &lines(&slice(&plate, o.strength, o.planning), &plate)[11];
        let walls = lines.iter().filter(|line| line.kind.wall_depth().is_some());
        assert_eq!(walls.map(|line| line.path).collect::<BTreeSet<_>>().len(), loops);
        let um = |mm: f64| (mm * 1000.).round() as i32;
        let mut middle: Vec<_> = lines
            .iter()
            .filter_map(|line| {
                let MoveKind::Line(fill) = line.kind else { return None };
                let [a, b] = line.ends;
                assert!((a[1] - b[1]).abs() < 0.002 && (a[0] + b[0]).abs() < 0.002, "{:?}", line.ends);
                Some((fill, um(a[1]), um(a[0].abs()), um(line.width)))
            })
            .collect();
        middle.sort_by_key(|line| line.1);
        assert_eq!(middle.len(), expected.len(), "{middle:?}");
        for (a, b) in middle.iter().zip(&expected) {
            assert!((a.0, a.3) == (b.0, b.3), "{a:?} {b:?}");
            assert!(a.1.abs_diff(b.1) <= 1 && a.2.abs_diff(b.2) <= 1, "{a:?} {b:?}");
        }
    }
}

/// Lines with round sides have no room for them if they are narrower than 0.215 of their height.
#[test]
fn lines_narrower_than_their_layer_allows_are_refused() {
    use OptionKey::*;
    let plate = blocks(&[[[0.; 3], [12., 9., 3.]]]);
    for key in [OuterWidth, InnerWidth, SolidWidth, TopWidth, SparseWidth, FirstWidth, FirstFillWidth] {
        let mut o = PrintOptions { planning: x1_carbon(), strength: standard(), ..Default::default() };
        key.set(&mut o, 0.04);
        let engine = Slicer::default();
        let plan = plan_for_x1_carbon(&engine, &plate, o.strength, LAYER, o.planning);
        let error = engine.slice(plan, &AtomicBool::new(false)).err().unwrap_or_else(|| panic!("{key:?}"));
        assert!(error.contains("0.04 mm are too narrow for layers of 0.2 mm"), "{key:?}: {error}");
    }
}

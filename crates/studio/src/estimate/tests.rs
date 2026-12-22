// SPDX-License-Identifier: AGPL-3.0-only
//! The expected listings and times are what `GCodeProcessor` of Bambu Studio v02.09.02.62 makes
//! of these lines.
use super::*;

/// A Bambu Lab X1 Carbon.
fn machine(filaments: usize) -> Machine {
    Machine {
        max_speeds: [500., 500., 20., 30.],
        max_accelerations: [20_000., 20_000., 500., 5000.],
        jerks: [9., 9., 3., 2.5],
        min_speeds: [0.; 2],
        accelerations: [20_000., 5000., 20_000.],
        load_time: 29.,
        unload_time: 28.,
        leveling_time: 260.,
        first_layer_height: 0.2,
        nozzle_offset: [0., 2.],
        filaments,
        layers_by_tag: false,
    }
}

/// What Studio reads: the listing without its marks, and with the lines that hold their places.
fn unmarked(listing: &str) -> Vec<&str> {
    let kept = |line| {
        let is = |start: &str| str::starts_with(line, start);
        match line {
            _ if is("; model printing time: ") => Some(DURATION),
            _ if is("M73 P0 R") => Some(FIRST_MARK),
            "M73 P100 R0" => Some(LAST_MARK),
            _ if is("M73 P") || is("M73 C") || is("M73 E") => None,
            _ => Some(line),
        }
    };
    listing.lines().filter_map(kept).collect()
}

/// Compares the marks with Studio's, and the seconds bit for bit.
fn check(listing: &str, filaments: usize, total: f64, prepare: f32) {
    let lines = unmarked(listing);
    let estimate = estimate(lines.iter().copied(), &machine(filaments));
    assert_eq!(estimate.apply(lines), listing);
    assert_eq!(estimate.total.to_bits(), total.to_bits(), "{}", estimate.total);
    assert_eq!(estimate.prepare.to_bits(), prepare.to_bits(), "{}", estimate.prepare);
}

/// Levelling takes time only between M622 J1 and M623. The marks lag behind by G28 and G0,
/// which only the times count.
#[test]
fn a_print_is_marked_like_studio_marks_it() {
    let listing = "\
; model printing time: 46s; total estimated time: 5m 57s
M73 P0 R5
; FEATURE: Custom
G28
G29
M622 J1
G29
M623
G1 X60 Y60 Z10 F12000
G4 S50
; MACHINE_START_GCODE_END
M83
G1 Z.2 F1200
; FEATURE: Outer wall
M204 S5000
M73 P86 R0
G1 X100 Y60 E3 F300
M73 P87 R0
G1 X100 Y100 E3
M73 P89 R0
G3 X60 Y100 I-20 J0 E5
M73 P91 R0
G1 X60 Y60 E3
G0 X10 Y10 F30000
M73 P95 R0
G1 E-.8 F1800
M73 L1
M73 P97 R0
G1 X20 Y10
G1 X60 F300
; MACHINE_END_GCODE_START
G1 X65 Y245 F12000
M73 P100 R0
";
    check(listing, 1, f64::from_bits(0x4076_56f5_0e09_0000), f32::from_bits(0x439b_86f3));
}

/// A stop behind a move that takes no time stays at 0, which misleads the search for the next.
#[test]
fn stops_are_counted_down_like_in_studio() {
    let listing = "\
; model printing time: 7m 58s; total estimated time: 7m 58s
M73 P0 R7
M73 C2
G91
M83
G1 X50 E1 F6000
; PAUSE_PRINTING
G4 S100
M73 P30 R5
G1 X-50 E1
G1 X50 E1
G4 S45
M73 C0.01
G1 X-50 E1
G1 X10 E1
; COLOR_CHANGE,T0,#0B2C7A
G4 S130
G1 X-10 E1
M73 P57 R3
G1 X50 E1
G1 X-50 E1
M73 P58 R3
G1 F9000
; PAUSE_PRINTING
G4 S200
G1 X50 E1
M73 P99 R0
G1 X-50 E1
M73 P100 R0
";
    check(listing, 1, f64::from_bits(0x407d_eea6_1308_0000), 0.);
}

/// T1000 is a signal. The change in the G-code that ends the machine takes time, but is not
/// announced.
#[test]
fn changes_of_filament_are_counted_down() {
    let listing = "\
; model printing time: 4m 30s; total estimated time: 4m 30s
M73 P0 R4
T0
M73 P31 R3
G1 X5 F600
; MACHINE_START_GCODE_END
T0
M73 P32 R3
G1 X50
T1
M73 E2
; FLUSH_START
M73 P33 R2
G1 X51 E1
; FLUSH_END
M73 P54 R2
G1 X60
M1020 S2
M73 E1
M73 P55 R2
G1 X70
T2
T1000
T0
M73 E0
M73 P76 R1
G1 X10
; MACHINE_END_GCODE_START
T1
M73 P99 R0
G1 X5
M73 P100 R0
";
    check(listing, 3, f64::from_bits(0x4070_e006_47a0_0000), 0.);
}

/// `M221 S;` saves the flow of the printer, but Studio reads a flow of zero. Then nothing
/// limits the speed of the filament.
#[test]
fn a_flow_without_a_number_is_zero() {
    let listing = "\
; model printing time: 0.814020s; total estimated time: 0.814020s
M73 P0 R0
M83
G1 X10 E9 F6000
M73 P37 R0
G1 X20 E9
M221 S;
M73 P74 R0
G1 X30 E9
M73 P86 R0
G1 X40 E9
M73 P100 R0
";
    check(listing, 1, f64::from_bits(0x3fea_0c73_2000_0000), 0.);
}

/// Without a line to its end, the angle of an arc is zero, and not a half turn.
#[test]
fn an_arc_that_ends_at_its_centre_takes_no_time() {
    let listing = "\
; model printing time: 0.259983s; total estimated time: 0.259983s
M73 P0 R0
M83
G1 X10 Y10 E1 F6000
M73 P56 R0
G3 X9 Y9 I-1 J-1 E1
G1 X20 E1
M73 P100 R0
";
    check(listing, 1, f64::from_bits(0x3fd0_a38e_0000_0000), 0.);
}

#[test]
fn a_single_move_takes_no_time() {
    let listing = "\
; model printing time: 0.000000s; total estimated time: 0.000000s
M73 P0 R0
G1 X100 F6000
G4 S30
M73 P100 R0
";
    check(listing, 1, 0., 0.);
}

/// More moves than the queue holds, with curves, corners and arcs.
fn long() -> Vec<String> {
    let mut lines = vec![FIRST_MARK.into(), "M83".into(), "G1 X100 Y100 Z.2 F9000".into()];
    lines.push("; FEATURE: Outer wall".into());
    lines.extend((0..600).map(|i| {
        let (x, y, e) = (100 + i * i % 37, 100 + i * 7 % 31, i % 9);
        if i % 5 == 4 {
            format!("G2 X{x} Y{y} I{} J{} E.{e}1", i % 7 + 1, i % 3)
        } else {
            format!("G1 X{x} Y{y} E.{e}1 F{}", 1200 + i * i % 6000)
        }
    }));
    lines.push(LAST_MARK.into());
    lines
}

#[test]
fn a_long_queue_is_planned_in_parts() {
    let lines = long();
    let estimate = estimate(lines.iter().map(String::as_str), &machine(1));
    assert_eq!(estimate.total.to_bits(), 0x4067_8a47_f06f_0800);
    assert_eq!(estimate.marks.len(), 103);
}

#[test]
fn parts_read_apart_are_the_whole_listing() {
    let lines = long();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut joined = Listing::default();
    for part in lines.chunks(7) {
        joined.extend(&Listing::read(part.iter().copied()));
    }
    let whole = Listing::read(lines);
    assert_eq!(joined, whole);
    assert_eq!(plan(&joined, &machine(1)), plan(&whole, &machine(1)));
}

#[test]
fn durations_leave_out_leading_zeros() {
    let seconds = [90_061.2, 7261.2, 61., 12.2, 0.5];
    assert_eq!(seconds.map(clock), ["1d 1h 1m 1s", "2h 1m 1s", "1m 1s", "12s", "0.500000s"]);
}

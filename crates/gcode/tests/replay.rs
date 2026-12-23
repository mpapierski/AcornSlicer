use gcode::{Dialect, Instruction, Mode, State, parse};
use std::f64::consts::PI;

fn execute(code: &str) -> State {
    let mut state = State::default();
    for line in code.lines() {
        let op = parse(line);
        assert!(
            !matches!(op, Instruction::Unknown(_) | Instruction::Invalid(_)),
            "{line}"
        );
        state.apply(&op);
    }
    state
}

#[test]
fn compact_words_comments_and_opaque_firmware_keep_line_identity() {
    assert_eq!(parse("  (skip) ; nothing"), Instruction::Empty);
    assert_eq!(
        parse("g01x-1.25Y.42 (here) z0e+1f90; ok"),
        parse("G1 X-1.25 Y0.42 Z0 E1 F90")
    );
    for line in [
        "M1002 judge_flag xyz ; 保留",
        "  M620.1 E F120",
        "T1000",
        "G1 X1 Q4",
        "G2 X1 R1",
        "µ",
    ] {
        let op = parse(line);
        assert_eq!(op, Instruction::Unknown(line.into()));
        let mut state = execute("M83\nG1 X0 Y5 Z9");
        let s = state.apply(&op);
        assert_eq!(s.before, s.after);
        assert_eq!((s.distance, s.delta_e), (None, None));
    }
    for line in [
        "G1 X",
        "G1 X1X2",
        "G1 XNaN",
        "G1 F0",
        "G1 X1 (oops",
        "M106 S266",
        "G3 X1 I0",
        "M109",
        "G4 P-1",
    ] {
        assert_eq!(parse(line), Instruction::Invalid(line.into()), "{line}");
    }
}

#[test]
fn objects_that_the_printer_can_leave_out_have_bits() {
    use gcode::Objects::*;
    for (line, objects) in [
        ("M624 AwAAAAAAAAA=", Start(3)),
        ("M624 AAAAAAAAAIA= ; last", Start(1 << 63)),
        ("M625", Stop),
        ("M639 AAAAAAAAAAA=", Remaining(0)),
        ("M639 //////////8=", Remaining(u64::MAX)),
    ] {
        let op = parse(line);
        assert_eq!(op, Instruction::Objects(objects));
        let mut state = execute("M83\nG1 X0 Y5 Z9");
        let step = state.apply(&op);
        assert_eq!(step.before, step.after);
    }
    // Other numbers of bytes, no padding, or bits after the last byte.
    for line in ["M624", "M624 S1", "M624 AwAAAA==", "M624 AwAAAAAAAAAA", "M639 AwAAAAAAAAB=", "M625 S1"] {
        assert_eq!(parse(line), Instruction::Unknown(line.into()), "{line}");
    }
}

#[test]
fn relative_and_absolute_moves_handle_partial_home_and_physical_offsets() {
    let mut state = execute("G28 X Y\nG1 X2 Y3 Z4 F60\nG92 X-2 E4");
    assert_eq!(state.homed, [true, true, false]);
    assert_eq!(state.xyz.map(Option::unwrap), [2., 3., 4.]);
    let s = state.apply(&parse("G1 X1 Z8 E5.5"));
    assert_eq!(s.after.xyz.map(Option::unwrap), [5., 3., 8.]);
    assert_eq!(s.distance, Some(5.));
    assert_eq!(s.delta_e, Some(1.5));
    state.apply(&parse("G91"));
    let s = state.apply(&parse("G1 X-1 E-2"));
    assert_eq!(s.after.xyz[0], Some(4.));
    assert_eq!(s.after.e, Some(3.5));
    assert_eq!(s.delta_e, Some(-2.));
    assert_eq!(s.after.feed, Some(60.));
    state.apply(&parse("G28 Z"));
    assert_eq!(state.xyz, [Some(4.), Some(3.), None]);
    assert_eq!(state.homed, [true; 3]);
    assert_eq!(state.apply(&parse("G1 Z1")).distance, None);
}

#[test]
fn dialects_override_extrusion_differently_and_no_zero_is_invented() {
    for dialect in [Dialect::Marlin, Dialect::Klipper] {
        let mut state = State::new(dialect);
        assert_eq!(state.apply(&parse("G1 E4")).delta_e, None);
        state.apply(&parse("M83"));
        state.apply(&parse("G90"));
        let step = state.apply(&parse("G1 E1"));
        assert_eq!(
            step.delta_e,
            Some(if dialect == Dialect::Klipper { 1. } else { -3. })
        );
        state.apply(&parse("G91"));
        state.apply(&parse("M82"));
        assert_eq!(
            state.extrusion_mode() == Mode::Relative,
            dialect == Dialect::Klipper
        );
    }
    let mut state = execute("M83\nG20");
    let step = state.apply(&parse("G1 X1 E2 F10"));
    assert_eq!(step.delta_e, Some(50.8));
    assert_eq!(step.after.e, None);
    assert_eq!(step.after.feed, Some(254.));
    assert_eq!(step.after.xyz, [Some(25.4), None, None]);
}

#[test]
fn heater_fan_and_tool_commands_track_targets_separately() {
    let mut state = execute("M109 R215\nM190 S60\nM106 P2 S127\nM106\nM107\nT1\nG28");
    assert_eq!(
        (state.nozzle, state.bed, state.tool),
        (Some(215.), Some(60.), Some(1))
    );
    assert_eq!(state.fans, [Some(0), None, Some(127), None]);
    state.apply(&parse("SET_HEATER_TEMPERATURE TARGET=235 HEATER=extruder"));
    assert_eq!(state.nozzle, Some(235.));
    state.apply(&parse("TURN_OFF_HEATERS"));
    assert_eq!((state.nozzle, state.bed), (Some(0.), Some(0.)));
    state.apply(&parse("M84"));
    assert_eq!(state.motors, Some(false));
}

#[test]
fn xy_arcs_include_direction_extra_turns_and_linear_z_lift() {
    for (line, length) in [
        ("G3 X0 Y1 I-1", PI / 2.),
        ("G2 X0 Y1 I-1", 3. * PI / 2.),
        ("G3 I-1 P2", 4. * PI),
        ("G3 I-1 Z1", (2. * PI).hypot(1.)),
    ] {
        let mut state = execute("G1 X1 Y0 Z0");
        let step = state.apply(&parse(line));
        assert!((step.distance.unwrap() - length).abs() < 1e-8, "{line}");
    }
    let mut state = execute("G1 X1 Y0 Z0\nG18");
    assert_eq!(state.apply(&parse("G2 I-1")).distance, None);
}

#[test]
fn legacy_acceleration_leaves_retraction_and_axis_limits_intact() {
    let state = execute(
        "M201 X20000 Y20000 Z500 E5000\nM203 X500 Y500 Z20 E30\nM204 P12000 R5000 T9000\nM205 X9.00 Y9 Z3 E2.50\nM204 S500",
    );
    let controls = state.controller;
    assert_eq!(controls.acceleration, Some([20000, 20000, 500, 5000]));
    assert_eq!(controls.velocity, Some([500, 500, 20, 30]));
    assert_eq!(controls.jerk_hundredths, Some([900, 900, 300, 250]));
    assert_eq!(
        (controls.print, controls.travel, controls.retract),
        (Some(500), Some(500), Some(5000))
    );
    for line in [
        "M204 S0",
        "M204 S-7",
        "M204 S1.7",
        "M203 X1 Y2 Z3 E0",
        "M201 X1 Y2 Z3 E4 E5",
        "M205 E2.55 Z0 X0 Y-1",
    ] {
        assert!(matches!(parse(line), Instruction::Invalid(_)), "{line}");
    }
    for line in ["M204 P300", "M205 X120", "M204 S500 R600", "M201.2 K1.0"] {
        assert!(matches!(parse(line), Instruction::Unknown(_)), "{line}");
    }
}

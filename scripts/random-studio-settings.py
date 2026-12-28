#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Writes random combinations of settings for `studio_parity --edits`.

random-studio-settings.py SEED COUNT [--presets] [--bases MANIFEST] > FILE

Each line sets two to seven settings, first as our options, then as Bambu Studio has them. With
--presets only Studio's are given, so that they pass through our import. With --bases each line
edits another process and material for the X1 Carbon from Studio's own, such as
/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json. A seed always gives the same
lines.
"""
import argparse, json, pathlib, random


def number(low, high, decimals=0, unit=""):
    """Any number between two limits."""
    def value(rng):
        text = f"{rng.uniform(low, high):.{decimals}f}" if decimals else str(rng.randint(low, high))
        text = text.rstrip("0").rstrip(".") if decimals else text
        return text, text + unit
    return value


def one_of(*values, unit=""):
    """One of these, each the same on both sides or a pair."""
    pairs = [v if isinstance(v, tuple) else (v, v + unit) for v in values]
    return lambda rng: rng.choice(pairs)


WIDTH = number(.36, .65, 2)
SETTINGS = {
    ("Walls", "wall_loops"): number(0, 6),
    ("TopLayers", "top_shell_layers"): number(0, 7),
    ("BottomLayers", "bottom_shell_layers"): number(0, 6),
    ("Infill", "sparse_infill_density"): one_of(*map(str, (0, 1, 7, 10, 15, 20, 25, 33, 50, 70, 90, 99, 100)), unit="%"),
    ("SparsePattern", "sparse_infill_pattern"): one_of(("1", "grid"), ("2", "gyroid")),
    ("InfillDirection", "infill_direction"): number(0, 180),
    ("FirstLayerHeight", "initial_layer_print_height"): number(.1, .3, 2),
    ("LayerHeight", "layer_height"): number(.08, .28, 2),
    ("ElephantFoot", "elefant_foot_compensation"): number(0, .3, 2),
    ("AutoBrim", "brim_type"): one_of(("0", "no_brim")),
    ("BrimGap", "brim_object_gap"): number(0, .3, 2),
    ("InfillOverlap", "infill_wall_overlap"): number(0, 50, unit="%"),
    ("OuterWidth", "outer_wall_line_width"): WIDTH,
    ("InnerWidth", "inner_wall_line_width"): WIDTH,
    ("SparseWidth", "sparse_infill_line_width"): WIDTH,
    ("SolidWidth", "internal_solid_infill_line_width"): WIDTH,
    ("TopWidth", "top_surface_line_width"): WIDTH,
    ("FirstWidth", "initial_layer_line_width"): WIDTH,
    ("FirstFillWidth", "initial_layer_infill_line_width"): WIDTH,
    ("LineWidth", "line_width"): WIDTH,
    ("WallResolution", "resolution"): one_of("0", "0.001", "0.002", "0.012", "0.03", "0.05", "0.1"),
    ("SliceClosingRadius", "slice_closing_radius"): one_of("0", "0.01", "0.02", "0.049", "0.08"),
    ("MaxFlow", "filament_max_volumetric_speed"): number(2, 25),
    ("Multiplier", "filament_flow_ratio"): number(.9, 1.1, 2),
    ("WallSpeed", "outer_wall_speed"): number(20, 300),
    ("InnerWallSpeed", "inner_wall_speed"): number(20, 350),
    ("SmallLoopSpeed", "small_perimeter_speed"): number(0, 250),
    ("SmallLoopRadius", "small_perimeter_threshold"): one_of("0.5", "1.5", "3", "4.25", "6.5", "10", "25", "1000"),
    ("InfillSpeed", "sparse_infill_speed"): number(20, 350),
    ("SkinSpeed", "internal_solid_infill_speed"): number(20, 300),
    ("TopSpeed", "top_surface_speed"): one_of("30", "120", "250", ("-1", "0")),
    ("FirstLayerSpeed", "initial_layer_speed"): number(15, 80),
    ("FirstFillSpeed", "initial_layer_infill_speed"): number(15, 120),
    ("GapSpeed", "gap_infill_speed"): number(0, 250),
    ("GapFilter", "filter_out_gap_fill"): number(0, 5, 1),
    ("ThinWalls", "detect_thin_wall"): one_of("1"),
    ("OverhangWalls", "detect_overhang_wall"): one_of("0"),
    ("SingleTopWall", "top_one_wall_type"): one_of(("0", "not apply"), ("2", "topmost")),
    ("SingleFirstWall", "only_one_wall_first_layer"): one_of("1"),
    ("TopAreaThreshold", "top_area_threshold"): number(0, 500, unit="%"),
    ("MinimumSparseArea", "minimum_sparse_infill_area"): number(0, 80),
    ("MonotonicTop", "top_surface_pattern"): one_of(("0", "zig-zag"), ("2", "monotonic")),
    ("MonotonicBottom", "bottom_surface_pattern"): one_of(("0", "zig-zag")),
    ("MonotonicSubTop", "sub_top_surface_pattern"): one_of(("0", "zig-zag")),
    ("BridgeAngle", "bridge_angle"): number(0, 360),
    ("BridgeFlow", "bridge_flow"): number(.4, 1.6, 2),
    ("ThickBridges", "thick_bridges"): one_of("1"),
    ("BridgeSpeed", "bridge_speed"): number(10, 100),
    ("OverhangWallSpeed", "overhang_totally_speed"): number(5, 60),
    ("OverhangQuarter", "overhang_1_4_speed"): number(0, 100),
    ("OverhangHalf", "overhang_2_4_speed"): number(0, 100),
    ("OverhangThreeQuarters", "overhang_3_4_speed"): number(0, 80),
    ("OverhangFull", "overhang_4_4_speed"): number(0, 60),
    ("VerticalShellSpeed", "vertical_shell_speed"): number(30, 250),
    ("TravelSpeed", "travel_speed"): number(100, 500),
    ("OuterAccel", "outer_wall_acceleration"): one_of("0", "2000", "8000"),
    ("InnerAccel", "inner_wall_acceleration"): one_of("0", "3000", "9000"),
    ("TopAccel", "top_surface_acceleration"): one_of("0", "1000", "4000"),
    ("FirstAccel", "initial_layer_acceleration"): one_of("0", "300", "2000"),
    ("SparseAccel", "sparse_infill_acceleration"): one_of("3000", "7000"),
    ("ShortTravelAccel", "travel_short_distance_acceleration"): one_of("0", "100", "1000"),
    ("RetractDistance", "retraction_length"): number(0, 2, 1),
    ("RetractSpeed", "retraction_speed"): number(10, 30),
    ("DeretractSpeed", "deretraction_speed"): number(0, 30),
    ("RetractOnLayerChange", "retract_when_changing_layer"): one_of("0"),
    ("ReduceInfillRetraction", "reduce_infill_retraction_mode"): one_of(("0", "Disabled")),
    ("MinTravel", "retraction_minimum_travel"): one_of("0", "0.2", "0.8", "1.5", "3", "10"),
    ("SeamGap", "seam_gap"): one_of(("0", "0%"), ("0.02", "5%"), ("0.16", "40%")),
    ("WallSeam", "seam_position"): one_of(("1", "nearest"), ("2", "back"), ("3", "random")),
    ("SeamsAvoidOverhangs", "seam_placement_away_from_overhangs"): one_of("1"),
    ("Hop", "z_hop_types"): one_of(("Normal", "Normal Lift"), ("Slope", "Slope Lift"), ("Spiral", "Spiral Lift")),
    ("HopHeight", "z_hop"): number(0, 1, 1),
    ("HopAbove", "retract_lift_above"): number(0, 5, 1),
    ("HopBelow", "retract_lift_below"): one_of("0.4", "3", "7.5", "15", ("-1", "0")),
    ("Wipe", "wipe"): one_of("0"),
    ("WipeDistance", "wipe_distance"): number(0, 8, 1),
    ("BeforeWipe", "retract_before_wipe"): number(0, 100, unit="%"),
    ("DetectNarrow", "detect_narrow_internal_solid_infill"): one_of("0"),
    ("DetectFloating", "detect_floating_vertical_shell"): one_of("0"),
    ("VerticalShell", "ensure_vertical_shell_thickness"): one_of("disabled", "partial"),
    ("SlowShortLayers", "slow_down_for_layer_cooling"): one_of("0"),
    ("MinLayerTime", "slow_down_layer_time"): number(0, 40),
    ("MinPrintSpeed", "slow_down_min_speed"): number(0, 60),
    ("FanMin", "fan_min_speed"): number(0, 100),
    ("FirstFanLayers", "close_fan_the_first_x_layers"): number(0, 6),
    ("Nozzle", "nozzle_temperature"): number(200, 240),
    ("FirstNozzle", "nozzle_temperature_initial_layer"): number(200, 240),
    ("MaxX", "machine_max_speed_x"): number(100, 500),
    ("MaxZ", "machine_max_speed_z"): number(5, 20),
    ("AccelY", "machine_max_acceleration_y"): number(1000, 20000),
    ("AccelZ", "machine_max_acceleration_z"): number(100, 500),
    ("Sequence", "print_sequence"): one_of(("ByObject", "by object")),
    ("HeadRadius", "extruder_clearance_max_radius"): one_of("20", "47.5", "68"),
    ("SupportSpeed", "support_speed"): number(0, 500),
    ("RaftGap", "raft_contact_distance"): one_of("0", "0.2"),
}
# Only presets have speeds as a share of others.
PERCENTAGES = {
    ("SmallLoopSpeed", "small_perimeter_speed"): number(10, 130, 1, "%"),
    ("VerticalShellSpeed", "vertical_shell_speed"): number(20, 130, 1, "%"),
}


def presets(manifest):
    """Printers, each with the processes and materials that fit."""
    entries = json.loads(manifest.read_text())
    folder = manifest.with_suffix("")
    docs = {}
    for kind in ("process", "filament"):
        for entry in entries[f"{kind}_list"]:
            docs[entry["name"]] = kind, json.loads((folder / entry["sub_path"]).read_text())

    def printers(name):
        doc = docs[name][1]
        own = doc.get("compatible_printers")
        return own if own is not None else printers(doc["inherits"]) if doc.get("inherits") else []

    names = [f"Bambu Lab X1 Carbon {nozzle} nozzle" for nozzle in ("0.2", "0.4", "0.6", "0.8")]
    shown = sorted(name for name, (_, doc) in docs.items() if doc.get("instantiation") == "true")
    fits = {printer: [name for name in shown if printer in printers(name)] for printer in names}
    kinds = "process", "filament"
    return {p: [[name for name in fits[p] if docs[name][0] == kind] for kind in kinds] for p in names}


def main():
    parser = argparse.ArgumentParser(usage=__doc__)
    parser.add_argument("seed", type=int)
    parser.add_argument("count", type=int)
    parser.add_argument("--presets", action="store_true")
    parser.add_argument("--bases", type=pathlib.Path)
    args = parser.parse_args()
    rng, lines = random.Random(args.seed), []
    printers = presets(args.bases) if args.bases else {}
    while len(lines) < args.count:
        ours, theirs = [], []
        for our_name, studio_name in rng.sample(list(SETTINGS), rng.randint(2, 7)):
            key = our_name, studio_name
            shares = args.presets and key in PERCENTAGES and rng.random() < .5
            our_value, studio_value = (PERCENTAGES if shares else SETTINGS)[key](rng)
            ours.append(f"{our_name}={our_value}")
            theirs.append(f"{studio_name}={studio_value}")
        base = ""
        if printers:
            printer = rng.choice(list(printers))
            base = f"[{'; '.join([printer, *map(rng.choice, printers[printer])])}] "
            # Studio has this one as a share of the nozzle.
            nozzle = float(printer.split()[-2])
            gap = {f"SeamGap={share * .4:g}": f"SeamGap={share * nozzle:g}" for share in (.05, .4)}
            ours = [gap.get(value, value) for value in ours]
        line = base + (", ".join(theirs) if args.presets else f"{', '.join(ours)} | {', '.join(theirs)}")
        if line not in lines:
            lines.append(line)
    print("\n".join(lines))


main()

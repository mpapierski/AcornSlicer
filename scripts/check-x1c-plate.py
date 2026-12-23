#!/usr/bin/env python3
"""Compare local and Studio mesh-free X1C plates without extracting or executing them."""
import argparse
import hashlib
import json
import math
import re
import struct
import xml.etree.ElementTree as xml
import zipfile
from pathlib import Path


GCODE = "Metadata/plate_1.gcode"
MODEL = "3D/3dmodel.model"
IMAGES = {"plate_1.png", "plate_1_small.png", "plate_no_light_1.png", "pick_1.png", "top_1.png"}
PARTS = {MODEL, "[Content_Types].xml", "_rels/.rels", GCODE, GCODE + ".md5"} | {
    "Metadata/" + item for item in IMAGES | {
        "plate_1.json", "model_settings.config", "_rels/model_settings.config.rels",
        "slice_info.config", "project_settings.config", "filament_sequence.json", "cut_information.xml",
    }
}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def commands(section):
    lines = (" ".join(line.partition(";")[0].split()) for line in section.splitlines())
    return [line for line in lines if line]


def procedure_groups(gcode, studio):
    def between(a, b):
        return gcode.split(a, 1)[1].split(b, 1)[0]

    if studio:
        start = between("\n; FEATURE: Custom\n", "\n; MACHINE_START_GCODE_END")
        filament = between("\n; filament start gcode", "\n;VT0 ")
        end = between("\n; MACHINE_END_GCODE_START", "\n; EXECUTABLE_BLOCK_END")
    else:
        start = between("\n; FEATURE: Custom\n", "\n; filament start gcode")
        filament = between("\n; filament start gcode", "\nM204 S")
        end = gcode.rsplit("\n; FEATURE: Custom\n", 1)[1].removesuffix("M73 P100 R0\n")
    groups = [commands(s) for s in (start, filament, end)]
    if studio:
        groups = [[c for c in group if not c.startswith("M73 P")] for group in groups]
    check(list(map(len, groups)) == [514, 2, 63], "Unexpected procedure lengths")
    return groups


def stamps(groups):
    start, _, end = [group.copy() for group in groups]
    check(start[181].startswith("G29 A X"), "Missing leveling rectangle")
    start[181] = "G29 A X* Y* I* J*"
    end[3], end[32], end[33] = "G1 Z* F900", "G1 Z* F600", "G1 Z*"
    return [hashlib.sha256(("\n".join(lines) + "\n").encode()).hexdigest() for lines in (start, end)]


def check_cooling(gcode, profile, count):
    """Check both active fan channels at every model deposit in the Standard comparison."""
    off = int(profile["close_additional_fan_first_x_layers"][0])
    pwm = int(profile["additional_cooling_fan_speed"][0]) * 255 // 100
    layer = 0
    fans = {}
    seen = set()
    for line in gcode.splitlines():
        if line == "; CHANGE_LAYER":
            layer += 1
        if layer and line == "; FEATURE: Custom":
            break
        fields = line.partition(";")[0].split()
        if not fields:
            continue
        op = fields[0]
        if layer:
            check(op not in ("G4", "G04"), f"Unexpected stationary cooling wait on layer {layer}")
        if op not in ("M106", "M107", "G1", "G2", "G3"):
            continue
        words = {word[0]: word[1:] for word in fields[1:]}
        if op in ("M106", "M107"):
            fans[int(words.get("P", "0"))] = 0 if op == "M107" else int(words.get("S", "255"))
        elif layer and ("X" in words or "Y" in words) and float(words.get("E", "0")) > 0:
            check(fans.get(0) == (0 if layer == 1 else 255), f"Part fan on layer {layer}")
            check(fans.get(2) == (0 if layer <= off else pwm), f"Auxiliary fan on layer {layer}")
            seen.add(layer)
    check(seen == set(range(1, count + 1)), "Layer without deposition")


def check_progress(program):
    """Validate display updates independently of the slicer's source map."""
    updates = []
    for line in program:
        if line.split()[0] != "M73" or line.startswith("M73 L"):
            continue
        match = re.fullmatch(r"M73 P(\d+) R(\d+)", line)
        check(match, "Malformed progress command")
        updates.append(tuple(map(int, match.groups())))
    check(len(updates) >= 2 and program[0].startswith("M73 P0 R") and
          program[1].startswith("M201 ") and program[-1] == "M73 P100 R0", "Progress boundaries")
    for (p, r), (q, s) in zip(updates, updates[1:]):
        check(p < 100 and r > 0 and p <= q and r >= s and (p, r) != (q, s), "Progress sequence")


def read(path, studio):
    with zipfile.ZipFile(path) as archive:
        check(len(archive.namelist()) == len(PARTS) and set(archive.namelist()) == PARTS, "Plate parts")
        check(archive.testzip() is None, "ZIP CRC")
        data = {part: archive.read(part) for part in PARTS}
    code = data[GCODE]
    # The uppercase MD5 sidecar is required by the plate format.
    md5 = hashlib.md5(code, usedforsecurity=False).hexdigest().upper().encode()
    check(data[GCODE + ".md5"] == md5, "G-code checksum")
    for item in IMAGES:
        png = data["Metadata/" + item]
        side = 128 if "_small" in item else 512
        check(png[:8] == b"\x89PNG\r\n\x1a\n" and png[12:16] == b"IHDR", item)
        check(struct.unpack_from(">II", png, 16) == (side, side), item + " size")
    model = xml.fromstring(data[MODEL])
    check(model.get("unit") == "millimeter" and len(model.find("{*}build")) == 0, "Sliced model")
    producer = model.find("{*}metadata[@name='Application']").text
    check(producer.startswith("BambuStudio-") if studio else producer == "experimental_slicer", "Producer")
    xml.fromstring(data["[Content_Types].xml"])
    xml.fromstring(data["Metadata/cut_information.xml"])
    for item, main in [("_rels/.rels", MODEL), ("Metadata/_rels/model_settings.config.rels", GCODE)]:
        targets = [link.get("Target").lstrip("/") for link in xml.fromstring(data[item])]
        check(main in targets and all(t in PARTS for t in targets), item)

    def metadata(plate):
        return {tag.get("key"): tag.get("value") for tag in plate.findall("metadata")}

    plate, = xml.fromstring(data["Metadata/model_settings.config"]).findall("plate")
    settings = metadata(plate)
    check(settings["plater_id"] == "1" and settings["gcode_file"] == GCODE, "Plate index")
    check({v for k, v in settings.items() if k.endswith("_file")} == {GCODE} | {
        "Metadata/" + item for item in IMAGES if "_small" not in item
    }, "Plate images")
    sequence = json.loads(data["Metadata/filament_sequence.json"])
    check(sequence == {"plate_1": {"nozzle_sequence": [0], "optimal_assignment": [0], "sequence": [1]}},
          "Filament selection")
    project = json.loads(data["Metadata/project_settings.config"])
    for field, value in {
        "printer_model": "Bambu Lab X1 Carbon", "extruder_offset": ["0x2"], "nozzle_diameter": ["0.4"],
        "filament_ids": ["GFA00"], "filament_type": ["PLA"], "curr_bed_type": "Textured PEI Plate",
        "layer_height": "0.2", "use_relative_e_distances": "1",
    }.items():
        check(project[field] == value, field)
    for field, value in [("nozzle_temperature", "220"), ("textured_plate_temp", "55")]:
        check(project[field][0] == value, field)

    plate, = xml.fromstring(data["Metadata/slice_info.config"]).findall("plate")
    info = metadata(plate)
    obj, = plate.findall("object")
    filament, = plate.findall("filament")
    nozzle, = plate.findall("nozzle")
    check(info["index"] == "1" and info["outside"] == info["support_used"] == "false", "Plate status")
    check(filament.get("tray_info_idx") == "GFA00" and filament.get("type") == "PLA", "Filament")
    check(nozzle.get("id") == "0" and float(nozzle.get("nozzle_diameter")) == 0.4, "Nozzle")
    footprint = json.loads(data["Metadata/plate_1.json"])
    contact, = footprint["bbox_objects"]
    check(contact["name"] == obj.get("name") and contact["bbox"] == footprint["bbox_all"], "Contact")
    check(footprint["filament_colors"] == [filament.get("color")] and
          footprint["bed_type"] == "textured_plate", "Plate material")
    if not studio:
        check(info["printer_model_id"] == "BL-P001", "Machine identifier")
        check(str(contact["id"]) == obj.get("identify_id"), "Object index")
        check(code.startswith(b"; Inspection only"), "Missing preview warning")

    text = code.decode()
    planes = list(map(float, re.findall(r"^; Z_HEIGHT: ([.\d]+)", text, re.M)))
    count = int(re.search(r"^; total layer number: (\d+)", text, re.M)[1])
    check(len(planes) == text.count("\n; CHANGE_LAYER\n") == count > 0, "Layer count")
    check(all(math.isclose(z, i / 5) for i, z in enumerate(planes, 1)), "Layer sequence")
    check(float(re.search(r"^; max_z_height: ([.\d]+)", text, re.M)[1]) == planes[-1], "Final Z")
    use, = plate.findall("layer_filament_lists/layer_filament_list")
    check(use.get("filament_list") == "0" and use.get("layer_ranges") == f"0 {count - 1}", "Layer range")
    check_cooling(text, project, count)
    program = commands(text)
    if not studio:
        check_progress(program)
    notes = [c for c in program if c.startswith(("M73 L", "M991 ")) and c != "M991 S0 P-1"]
    check(notes == [c for i in range(count) for c in (f"M73 L{i+1}", f"M991 S0 P{i}")], "Notifications")
    return code, project, contact, planes, procedure_groups(text, studio)


def check_export(path, code, planes):
    """The exported header may differ. The entire replayed program must match."""
    data = path.read_bytes()
    start = b"; EXECUTABLE_BLOCK_START\n"
    end = b"; EXECUTABLE_BLOCK_END\n"
    check(data.count(start) == data.count(end) == 1 and data.endswith(end), "Executable markers")
    meta, body = data.removesuffix(end).split(start)
    check(meta.startswith(b"; HEADER_BLOCK_START\n; Generated by experimental_slicer\n"), "Producer")
    check(all(not line or line.startswith(b";") for line in meta.splitlines()), "Command in file header")
    check(all(b == 10 or b == 9 or 32 <= b < 127 for b in data), "Unexpected file byte")
    fields = meta.decode().splitlines()
    for entry in ("; printer_model = Bambu Lab X1 Carbon", "; nozzle_diameter = 0.4",
                  "; curr_bed_type = Textured PEI Plate", "; filament_type = PLA",
                  "; filament_diameter = 1.75", "; use_relative_e_distances = 1",
                  f"; total layer number: {len(planes)}", f"; max_z_height: {planes[-1]:g}"):
        check(fields.count(entry) == 1, "Missing or duplicate " + entry)
    check(body == code[code.index(b"\nM73 P0 R") + 1:], "Executable differs from the checked listing")
    return hashlib.sha256(data).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("local", type=Path)
    parser.add_argument("studio", type=Path)
    parser.add_argument("--listing", type=Path, help="Local G-code separately checked in the reader")
    parser.add_argument("--exported", type=Path, help="Local standalone X1C .gcode file")
    args = parser.parse_args()
    code, profile, contact, layers, procedures = read(args.local, False)
    reference, studio, other, planes, expected = read(args.studio, True)
    if args.listing:
        check(args.listing.read_bytes() == code, "Archive differs from checked listing")
    for field in ("print_settings_id", "filament_settings_id", "wall_loops", "line_width", "sparse_infill_density",
                  "top_shell_layers", "bottom_shell_layers", "additional_cooling_fan_speed",
                  "close_additional_fan_first_x_layers", "ensure_vertical_shell_thickness",
                  "detect_narrow_internal_solid_infill", "detect_floating_vertical_shell",
                  "top_shell_thickness", "bottom_shell_thickness",
                  "reduce_infill_retraction_mode"):
        check(profile[field] == studio[field], "Mismatched " + field)
    check(profile["ensure_vertical_shell_thickness"] == "enabled", "Unreinforced vertical shells")
    check(profile["detect_narrow_internal_solid_infill"] == "1", "Narrow solid infill disabled")
    check(profile["detect_floating_vertical_shell"] == "1", "Floating shell detection disabled")
    slot, = [i for i, v in enumerate(studio["print_extruder_variant"]) if v.endswith("Standard")]
    for field in ("wipe", "wipe_distance", "retract_before_wipe", "z_hop", "z_hop_types",
                  "retract_lift_above", "retract_lift_below", "retract_when_changing_layer", "retraction_minimum_travel", "retraction_length",
                  "retraction_speed", "enable_overhang_speed", "overhang_1_4_speed", "overhang_2_4_speed",
                  "overhang_3_4_speed", "overhang_4_4_speed", "overhang_totally_speed", "bridge_speed",
                  "vertical_shell_speed", "small_perimeter_speed", "small_perimeter_threshold"):
        check(profile[field] == [studio[field][slot]], "Different Standard tool " + field)
    check(layers == planes, "Different layer planes")
    check(procedures == expected, "Different machine procedures including dynamic coordinates")
    print(json.dumps({
        "layers": len(layers), "parts": len(PARTS),
        "progress_updates": code.count(b"\nM73 P"),
        "local_sha256": hashlib.sha256(code).hexdigest(),
        "export_sha256": check_export(args.exported, code, planes) if args.exported else None,
        "studio_sha256": hashlib.sha256(reference).hexdigest(),
        "procedure_stamps": stamps(expected),
        "max_contact_bound_delta_mm": max(abs(a - b) for a, b in zip(contact["bbox"], other["bbox"])),
        "contact_area_delta_mm2": contact["area"] - other["area"],
        "infill": [profile["sparse_infill_pattern"], studio["sparse_infill_pattern"]],
    }, indent=2))


if __name__ == "__main__":
    main()

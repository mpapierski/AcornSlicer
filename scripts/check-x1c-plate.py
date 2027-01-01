#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Reads a plate that we saved as .preview.gcode.3mf, with nothing of the code that wrote it.

check-x1c-plate.py STUDIO [PLATE]

STUDIO is what Bambu Studio wrote for the same part with the presets as they come: a listing, or a
plate with one. PLATE has to have the parts of a plate that Studio sliced, with the right checksums,
pictures and links. Its program for the printer has to be Studio's, byte for byte, and so does each
setting that it names. Prints the digests of the printer's own lines in STUDIO, which
crates/plate-archive/src/procedures.rs expects. A new version of Studio can need others.
"""
import argparse, collections, hashlib, json, pathlib, re, struct, xml.etree.ElementTree as xml, zipfile

GCODE = "Metadata/plate_1.gcode"
MODEL = "3D/3dmodel.model"
PICTURES = {f"Metadata/{name}.png" for name in ("plate_1", "plate_1_small", "plate_no_light_1", "pick_1", "top_1")}
PARTS = PICTURES | {MODEL, "[Content_Types].xml", "_rels/.rels", GCODE, GCODE + ".md5"} | {
    "Metadata/" + name for name in (
        "plate_1.json", "model_settings.config", "_rels/model_settings.config.rels", "slice_info.config",
        "project_settings.config", "filament_sequence.json", "cut_information.xml",
    )
}
# These describe the archive. Studio has no such settings.
OWN = {"name", "from", "version"}


def check(condition, message):
    if not condition:
        raise SystemExit(f"Wrong: {message}")


def listing(path):
    if not zipfile.is_zipfile(path):
        return path.read_text()
    with zipfile.ZipFile(path) as archive:
        return archive.read(GCODE).decode()


def program(text):
    """What the printer runs. Studio marks its end, and our plates end with it."""
    check("\nM73 P0 " in text, "no progress at the start of the program")
    return text[text.index("\nM73 P0 ") + 1 :].partition("; EXECUTABLE_BLOCK_END\n")[0]


def settings(text):
    block = text.partition("; CONFIG_BLOCK_START\n")[2].partition("; CONFIG_BLOCK_END")[0]
    return dict(line[2:].split(" = ", 1) for line in block.splitlines() if " = " in line)


def digests(text):
    """Of the commands before and after the model, without those numbers that follow from it."""
    def commands(begin, end):
        section = text.split(begin, 1)[1].split(end, 1)[0]
        lines = (" ".join(line.partition(";")[0].split()) for line in section.splitlines())
        return [line for line in lines if line and not line.startswith("M73 P")]

    start = commands("\n; FEATURE: Custom\n", "\n; MACHINE_START_GCODE_END")
    end = commands("\n; MACHINE_END_GCODE_START", "\n; EXECUTABLE_BLOCK_END")
    check((len(start), len(end)) == (514, 63), f"{len(start)} commands before the model and {len(end)} after it")
    check(start[181].startswith("G29 A X"), f"{start[181]} in place of the levelling")
    start[181] = "G29 A X* Y* I* J*"
    end[3], end[32], end[33] = "G1 Z* F900", "G1 Z* F600", "G1 Z*"
    return [hashlib.sha256(("\n".join(lines) + "\n").encode()).hexdigest() for lines in (start, end)]


def metadata(plate):
    return {tag.get("key"): tag.get("value") for tag in plate.findall("metadata")}


def read(path):
    """The listing of our plate and the settings that it names."""
    with zipfile.ZipFile(path) as archive:
        different = collections.Counter(archive.namelist())
        different.subtract(PARTS)
        check(not any(different.values()), f"parts {[name for name, count in different.items() if count]}")
        check(archive.testzip() is None, "checksum of a part")
        data = {part: archive.read(part) for part in PARTS}
    md5 = hashlib.md5(data[GCODE], usedforsecurity=False).hexdigest().upper().encode()
    check(data[GCODE + ".md5"] == md5, "checksum of the G-code")
    for name in PICTURES:
        side = 128 if "_small" in name else 512
        check(data[name][:8] == b"\x89PNG\r\n\x1a\n" and data[name][12:16] == b"IHDR", name)
        check(struct.unpack_from(">II", data[name], 16) == (side, side), f"size of {name}")

    model = xml.fromstring(data[MODEL])
    check(model.get("unit") == "millimeter" and len(model.find("{*}build")) == 0, "a model that is not empty")
    check(model.find("{*}metadata[@name='Application']").text == "experimental_slicer", "name of the program")
    xml.fromstring(data["[Content_Types].xml"])
    xml.fromstring(data["Metadata/cut_information.xml"])
    for name, main in (("_rels/.rels", MODEL), ("Metadata/_rels/model_settings.config.rels", GCODE)):
        targets = [link.get("Target").lstrip("/") for link in xml.fromstring(data[name])]
        check(main in targets and PARTS.issuperset(targets), name)
    (plate,) = xml.fromstring(data["Metadata/model_settings.config"]).findall("plate")
    names = metadata(plate)
    files = {value for key, value in names.items() if key.endswith("_file")}
    check(names["plater_id"] == "1" and names["gcode_file"] == GCODE, "number of the plate")
    check(files == {GCODE} | {name for name in PICTURES if "_small" not in name}, "files of the plate")
    sequence = json.loads(data["Metadata/filament_sequence.json"])
    check(sequence == {"plate_1": {"nozzle_sequence": [0], "optimal_assignment": [0], "sequence": [1]}}, "filaments")

    (plate,) = xml.fromstring(data["Metadata/slice_info.config"]).findall("plate")
    about = metadata(plate)
    (part,), (filament,), (nozzle,) = map(plate.findall, ("object", "filament", "nozzle"))
    check(about["index"] == "1" and about["outside"] == about["support_used"] == "false", "state of the plate")
    check(about["printer_model_id"] == "BL-P001", "printer")
    check(filament.get("tray_info_idx") == "GFA00" and filament.get("type") == "PLA", "filament")
    check(nozzle.get("id") == "0" and float(nozzle.get("nozzle_diameter")) == 0.4, "nozzle")
    footprint = json.loads(data["Metadata/plate_1.json"])
    (contact,) = footprint["bbox_objects"]
    check((contact["name"], str(contact["id"])) == (part.get("name"), part.get("identify_id")), "object")
    check(contact["bbox"] == footprint["bbox_all"], "place of the object")
    check(footprint["filament_colors"] == [filament.get("color")], "colour")
    check(footprint["bed_type"] == "textured_plate", "type of the bed")

    text = data[GCODE].decode()
    check(text.startswith("; Inspection only"), "no warning at the start of the G-code")
    layers = text.count("\n; CHANGE_LAYER\n")
    check(0 < layers == int(re.search(r"^; total layer number: (\d+)$", text, re.M)[1]), "number of layers")
    (use,) = plate.findall("layer_filament_lists/layer_filament_list")
    check((use.get("filament_list"), use.get("layer_ranges")) == ("0", f"0 {layers - 1}"), "layers of the filament")
    return text, json.loads(data["Metadata/project_settings.config"])


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("studio", type=pathlib.Path)
    parser.add_argument("plate", type=pathlib.Path, nargs="?")
    args = parser.parse_args()
    studio = listing(args.studio)
    print("START {}\nEND   {}".format(*digests(studio)))
    if args.plate is None:
        return
    text, ours = read(args.plate)
    check(program(text) == program(studio), "the program is not Studio's")
    theirs = settings(studio)
    check(OWN <= ours.keys(), "the archive does not say what it is")
    for name in ours.keys() - OWN:
        value = ",".join(ours[name]) if isinstance(ours[name], list) else ours[name]
        check(value == theirs.get(name, "").strip('"'), f"{name} = {value}, Studio has {theirs.get(name)}")
    print(f"{len(PARTS)} parts are right. The program and {len(ours) - len(OWN)} settings are Studio's")


if __name__ == "__main__":
    main()

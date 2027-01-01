#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Slices the parts of the parity corpus with the installed Bambu Studio, on a Mac.

studio-app-listings.py CORPUS [--only a,b] [--studio /Applications/BambuStudio.app]

Each CORPUS/cases/NAME that has a part.stl but no app.gcode gets one, from the presets of the X1
Carbon with the settings of the corpus: sparse infill along the axes, and inner walls first. It is
what shows that the reference program prints like the app: after this, let
crates/studio/oracle/corpus.py make the reference and compare the two.
"""
import argparse, json, pathlib, plistlib, subprocess, sys, tempfile

VERSION = "02.09.02.62"
PRESETS = {
    "machine": ("Bambu Lab X1 Carbon 0.4 nozzle", {"curr_bed_type": "Textured PEI Plate"}),
    "process": ("0.20mm Standard @BBL X1C", {
        "sparse_infill_pattern": "zig-zag",
        "infill_direction": "0",
        "wall_sequence": "inner wall/outer wall",
        "is_infill_first": "0",
    }),
    "filament": ("Bambu PLA Basic @BBL X1C", {}),
}


def preset(directory, name):
    """With everything that it inherits, as Studio's command line wants it."""
    settings = json.loads((directory / f"{name}.json").read_text())
    parent = settings.pop("inherits", None)
    merged = preset(directory, parent) if parent else {}
    for included in settings.pop("include", []):
        merged.update(preset(directory, included))
    return merged | settings


def prepare(app, work):
    """Writes the three presets to `work`."""
    version = plistlib.loads((app / "Info.plist").read_bytes()).get("CFBundleShortVersionString")
    if version != VERSION:
        sys.exit(f"{app.parent} is Bambu Studio {version}, not {VERSION}")
    for kind, (name, changes) in PRESETS.items():
        settings = preset(app / "Resources/profiles/BBL" / kind, name) | changes
        key = "print" if kind == "process" else "printer" if kind == "machine" else kind
        settings[f"{key}_settings_id"] = [name] if kind == "filament" else name
        (work / f"{kind}.json").write_text(json.dumps(settings))


def slice_part(app, work, case):
    with tempfile.TemporaryDirectory(dir=work) as out:
        command = [
            app / "MacOS/BambuStudio",
            "--load-settings", f"{work}/machine.json;{work}/process.json",
            "--load-filaments", work / "filament.json",
            # Studio may turn a part while it arranges it, also without an orientation.
            "--arrange", "1", "--orient", "0", "--allow-rotations=0",
            "--slice", "0", "--outputdir", out, case / "part.stl",
        ]
        done = subprocess.run(command, cwd=work, capture_output=True, text=True, errors="replace")
        listing = pathlib.Path(out) / "plate_1.gcode"
        if done.returncode or not listing.is_file():
            return f"Studio failed with status {done.returncode}: {(done.stdout + done.stderr).strip()[-300:]}"
        (case / "app.gcode").write_bytes(listing.read_bytes())
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("corpus", type=pathlib.Path)
    parser.add_argument("--only", default="")
    parser.add_argument("--studio", type=pathlib.Path, default=pathlib.Path("/Applications/BambuStudio.app"))
    args = parser.parse_args()
    app = args.studio.resolve() / "Contents"
    parts = sorted((args.corpus.resolve() / "cases").glob("*/part.stl"))
    wanted = [part.parent for part in parts if any(name in part.parent.name for name in args.only.split(","))]
    missing = [case for case in wanted if not (case / "app.gcode").exists()]
    failed = 0
    with tempfile.TemporaryDirectory() as directory:
        work = pathlib.Path(directory)
        prepare(app, work)
        for case in missing:
            problem = slice_part(app, work, case)
            failed += problem is not None
            print(f"{case.name}: {problem or 'written'}", flush=True)
    print(f"{len(missing) - failed} listings written, {failed} failed, {len(wanted) - len(missing)} were there")
    return int(failed > 0 or not wanted)


if __name__ == "__main__":
    sys.exit(main())

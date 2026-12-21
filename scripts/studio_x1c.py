"""Matched offline Bambu Studio invocation for the X1C comparison tools."""
import hashlib
import json
import plistlib
import subprocess


VERSION = "02.09.02.62"


def checked(path, expected):
    data = path.read_bytes()
    actual = hashlib.sha256(data).hexdigest()
    if actual != expected:
        raise ValueError(f"{path} has SHA-256 {actual}, expected {expected}")
    return data


def profile(directory, name):
    settings = json.loads((directory / f"{name}.json").read_text())
    parent = settings.pop("inherits", None)
    merged = profile(directory, parent) if parent else {}
    for included in settings.pop("include", []):
        merged.update(profile(directory, included))
    merged.update(settings)
    return merged


def prepare(studio, work):
    app = studio.resolve() / "Contents"
    with (app / "Info.plist").open("rb") as info:
        version = plistlib.load(info).get("CFBundleShortVersionString")
    if version != VERSION:
        raise ValueError(f"Expected Bambu Studio {VERSION}, found {version}")
    root = app / "Resources/profiles/BBL"
    printer = profile(root / "machine", "Bambu Lab X1 Carbon 0.4 nozzle")
    process = profile(root / "process", "0.20mm Standard @BBL X1C")
    filament = profile(root / "filament", "Bambu PLA Basic @BBL X1C")
    printer.update(printer_settings_id=printer["name"], curr_bed_type="Textured PEI Plate")
    process.update(
        print_settings_id=process["name"],
        sparse_infill_pattern="zig-zag",  # Studio's Rectilinear
        infill_direction="0",
        wall_sequence="inner wall/outer wall",
        is_infill_first="0",
    )
    filament.update(filament_settings_id=[filament["name"]])
    for name, settings in [("machine", printer), ("inner", process), ("filament", filament)]:
        (work / f"{name}.json").write_text(json.dumps(settings))
    return app


def slice_model(app, work, model, out, *, fixed_axes=False, **streams):
    # --orient 0 still permits in-plane rotation during arrangement.
    extra = ["--allow-rotations=0", "--export-3mf", "project.3mf"] if fixed_axes else []
    subprocess.run([
        app / "MacOS/BambuStudio",
        "--load-settings", f"{work}/machine.json;{work}/inner.json",
        "--load-filaments", work / "filament.json",
        "--arrange", "1", "--orient", "0", "--slice", "0",
        "--outputdir", out, *extra, model,
    ], cwd=work, check=True, **streams)

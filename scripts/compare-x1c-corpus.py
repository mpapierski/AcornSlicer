#!/usr/bin/env python3
"""Compare frozen local STL sets against the same offline Studio listings."""
import argparse
import hashlib
import json
import os
import plistlib
from pathlib import Path
import subprocess
import sys
import tempfile
from xml.etree import ElementTree
from zipfile import BadZipFile, ZipFile

from studio_x1c import VERSION, checked, prepare, slice_model

SPLITS = ("development", "held-out")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def save(path, data):
    with path.open("x") as f:
        json.dump(data, f, indent=2)
        f.write("\n")


def freeze(inputs, corpus):
    """Choose cases before slicing. Hold back the entire second set."""
    seen = {}
    manifest = {}
    for split in SPLITS:
        cases = {}
        for path in sorted((inputs / split).glob("*.stl")):
            key = digest(path)
            if key in seen:
                raise ValueError(f"{path} duplicates {seen[key]}")
            seen[key] = path
            cases[path.name] = key
        if not cases:
            raise ValueError(f"No .stl files in {inputs / split}")
        manifest[split] = cases
    corpus.mkdir(parents=True)
    save(corpus / "models.json", manifest)
    for key, path in seen.items():
        dest = corpus / key
        dest.mkdir()
        (dest / "part.stl").write_bytes(checked(path, key))


def verify_placement(project):
    with ZipFile(project) as archive:
        root = ElementTree.fromstring(archive.read("3D/3dmodel.model"))
    items = root.findall("./{*}build/{*}item")
    if len(items) != 1:
        raise ValueError(f"Expected one instance, got {len(items)}")
    for node in items + root.findall(".//{*}component"):
        if "transform" in node.attrib:
            transform = list(map(float, node.attrib["transform"].split()))
            if len(transform) != 12 or transform[:9] != [1, 0, 0, 0, 1, 0, 0, 0, 1]:
                raise ValueError(f"Unexpected rotation or scale in Studio transform {transform}")


def frozen_inputs(corpus, split):
    models = json.loads((corpus / "models.json").read_text())
    seen = set()
    for group in SPLITS:
        if not models[group]:
            raise ValueError(f"No {group} inputs")
        for name, key in models[group].items():
            if Path(name).name != name or not name.endswith(".stl"):
                raise ValueError(f"Invalid case name {name}")
            if len(key) != 64 or not all(c in "0123456789abcdef" for c in key) or key in seen:
                raise ValueError(f"Invalid or duplicate model digest for {name}")
            seen.add(key)
            if group == split:
                checked(corpus / key / "part.stl", key)
    return models[split]


def reference(studio, case, model):
    """Generate once and share across all implementations, including reruns."""
    listing = case / "plate_1.gcode"
    record = case / "reference.json"
    with tempfile.TemporaryDirectory(dir=case) as scratch:
        work = Path(scratch)
        app = prepare(studio, work)
        presets = {p.name: digest(p) for p in work.glob("*.json")}
        if record.exists():
            previous = json.loads(record.read_text())
            if (previous["presets"] != presets or previous["studio"] != VERSION
                    or not previous.get("fixed_axes")):
                raise ValueError("Changed reference presets or Studio version")
            checked(listing, previous["sha256"])
        else:
            if listing.exists():
                raise ValueError(f"Unverified reference at {listing}")
            out = work / "output"
            out.mkdir()
            with (case / "studio.log").open("w") as log:
                slice_model(app, work, model, out, fixed_axes=True, stdout=log, stderr=subprocess.STDOUT)
            verify_placement(out / "project.3mf")
            generated = out / listing.name
            os.link(generated, listing)
            save(record, dict(studio=VERSION, presets=presets, fixed_axes=True, sha256=digest(listing)))
    return listing


def measure(binary, reader, studio, model, listing, dest):
    dest.mkdir()
    # Do not inherit ablations, alternative settings, or preview names.
    env = {k: v for k, v in os.environ.items() if not k.startswith("SLICER_")}
    env.update(SLICER_BBL_MANIFEST=str(studio / "Contents/Resources/profiles/BBL.json"),
               SLICER_COMPARE_STUDIO_ROUTING="1", SLICER_COMPARE_GEOMETRY="1",
               SLICER_COMPARE_PREVIEW="model", RAYON_NUM_THREADS="4")
    with (dest / "plan.json").open("x") as plan, (dest / "slice.log").open("x") as log:
        process = subprocess.run([binary, model, listing], cwd=dest, env=env, stdout=plan, stderr=log)
    if process.returncode:
        return {"error": (dest / "slice.log").read_text().strip().split("\n")[-1][:400]}
    result = json.loads((dest / "plan.json").read_text())
    ours, other = result["ours"], result["bambu"]
    # Re-read both saved files with a common binary. Reject discrepancies
    # between the path planner and the text. Older plans may lack newer
    # diagnostics such as absolute per-layer differences.
    preview = dest / "target/x1c/inspection/model.preview.gcode"
    with (dest / "read.log").open("x") as log:
        proc = subprocess.run([reader, "--listings", preview, listing], cwd=dest, env=env,
                              stdout=subprocess.PIPE, stderr=log)
    if proc.returncode:
        return {"error": (dest / "read.log").read_text()[-400:]}
    saved = json.loads(proc.stdout)
    totals = saved["geometry"]["totals"]
    if result["geometry"]["totals"] != totals:
        raise ValueError("Saved footprints differ from comparison plan")
    for side in ["ours", "bambu"]:
        for attr in ["retractions", "travel"]:
            if result[side][attr] != saved[side][attr]:
                raise ValueError(f"{side} {attr} differs from comparison plan")
    all_paths = totals["all"]
    metrics = dict(
        layers=[len(ours["layers"]), len(other["layers"])],
        bounds=[ours["endpoint_bounds_mm"], other["endpoint_bounds_mm"]],
        iou=all_paths["iou"],
        absolute=saved["geometry"]["sum_absolute_errors"],
        difference_mm2=all_paths["symmetric_difference_mm2"],
        different_roles_mm2=all_paths["shared_different_roles_mm2"],
        path_mm=all_paths["ours"]["path_mm"] - all_paths["bambu"]["path_mm"],
        filament_mm=all_paths["ours"]["filament_mm"] - all_paths["bambu"]["filament_mm"],
        travel_mm=ours["travel"]["path_mm"] - other["travel"]["path_mm"],
        retractions=ours["retractions"] - other["retractions"],
        by_feature_mm2={k: v["symmetric_difference_mm2"] for k, v in totals["roles"].items()},
    )
    errors = {k: ours[k]["errors"] for k in (
        "physical_checks", "controller_checks", "travel_checks", "procedure_checks"
    )}
    errors.update(replay=ours["replay_errors"], invalid=ours["invalid"])
    if any(errors.values()):
        metrics["error"] = errors
    return metrics


def run(args):
    corpus = args.corpus.resolve()
    cases = frozen_inputs(corpus, args.split)
    binaries = {"baseline": args.baseline.resolve(), "candidate": args.candidate.resolve()}
    versions = {k: digest(v) for k, v in binaries.items()}
    output = args.output.resolve()
    output.mkdir(parents=True)
    save(output / "run.json", dict(split=args.split, cases=cases, binaries=versions))
    results = {}
    failed = False
    for name, key in cases.items():
        path = corpus / key
        model = path / "part.stl"
        dest = output / name
        dest.mkdir()
        row = {}
        results[name] = row
        try:
            listing = reference(args.studio, path, model)
            row["reference"] = digest(listing)
            for label, binary in binaries.items():
                try:
                    if digest(binary) != versions[label]:
                        raise ValueError(f"{label} binary changed during run")
                    row[label] = measure(binary, binaries["candidate"], args.studio, model, listing,
                                         dest / label)
                except (OSError, ValueError, KeyError) as exc:
                    row[label] = {"error": str(exc)}
                status = row[label].get("error")
                failed |= status is not None
                print(name, label, status if status is not None else "measured", flush=True)
        except (OSError, ValueError, KeyError, BadZipFile, ElementTree.ParseError,
                plistlib.InvalidFileException, subprocess.CalledProcessError) as exc:
            failed = True
            row["error"] = str(exc)
            print(name, "reference failed", exc, flush=True)
        save(dest / "result.json", row)
    save(output / "results.json", results)
    return int(failed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    lock = commands.add_parser("freeze", help="Snapshot development/*.stl and held-out/*.stl")
    lock.add_argument("inputs", type=Path)
    lock.add_argument("corpus", type=Path)
    compare = commands.add_parser("run", help="Use two prebuilt compare_x1c examples")
    compare.add_argument("corpus", type=Path)
    compare.add_argument("split", choices=SPLITS)
    compare.add_argument("baseline", type=Path)
    compare.add_argument("candidate", type=Path)
    compare.add_argument("output", type=Path)
    compare.add_argument("--studio", type=Path, default=Path("/Applications/BambuStudio.app"))
    args = parser.parse_args()
    try:
        if args.action == "freeze":
            freeze(args.inputs, args.corpus)
            return 0
        args.studio = args.studio.resolve()
        return run(args)
    except (OSError, ValueError, KeyError) as exc:
        parser.exit(1, f"{parser.prog} failed. {exc}\n")


if __name__ == "__main__":
    sys.exit(main())

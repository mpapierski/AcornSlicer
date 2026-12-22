#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Runs the oracle on the parity corpus of docs/studio-parity.md.

corpus.py references CORPUS   slice every part with studio-defined and compare the listing with
                              cases/NAME/reference.gcode, which is written if it is missing
corpus.py app CORPUS          compare each reference with cases/NAME/app.gcode, the listing of the
                              installed Bambu Studio
corpus.py dumps CORPUS OUT    write the state after every step to OUT/NAME.jsonl.zst

Options: --binary PATH (default build/studio-defined), --only a,b, --jobs 4
"""
import argparse, concurrent.futures, difflib, filecmp, pathlib, subprocess, sys, tempfile

HERE = pathlib.Path(__file__).resolve().parent
STEPS = (
    "object,layers,slice_loops,slices_closed,elephant_foot,fix_slicing_errors,lslices,perimeters,"
    "detect_surfaces_type,prepare_fill_surfaces,discover_vertical_shells,process_external_surfaces,"
    "discover_horizontal_shells,clip_fill_surfaces,bridge_over_infill,combine_adaptive_infill,"
    "combine_infill,discover_sub_top_surfaces,surface_fills,floating_loops,fills,brim,simplify_wall,"
    "simplify_infill,seam_candidates,seam_scores,seam_picked,seam_aligned,seam_scarf,visit,"
    "seam_placed,extrude"
)


def oracle(args, case, gcode, *more):
    command = [args.binary, "--config", case / "app.gcode", "--gcode", gcode, "--threads", "1", *more, case / "part.stl"]
    done = subprocess.run(command, capture_output=True, text=True)
    if done.returncode:
        raise RuntimeError(f"{case.name}: {done.stderr.strip().splitlines()[-1:]}")


def references(args, case):
    expected = case / "reference.gcode"
    if not expected.exists():
        oracle(args, case, expected)
        return "written"
    with tempfile.TemporaryDirectory() as work:
        listing = pathlib.Path(work) / "listing.gcode"
        oracle(args, case, listing)
        return None if filecmp.cmp(listing, expected, False) else "differs from the reference"


def app(args, case):
    ours, theirs = ((case / f"{name}.gcode").read_text(errors="surrogateescape").split("\n") for name in ("reference", "app"))
    if ours == theirs:
        return None
    changed = [line for line in difflib.unified_diff(ours, theirs, lineterm="", n=0) if line[0] in "+-"][2:]
    moves = [line for line in changed if not line[1:].startswith(("M73 ", ";"))]
    return f"{len(changed)} lines differ, {len(moves)} of them neither progress nor comments"


def dumps(args, case):
    dump = args.out / f"{case.name}.jsonl"
    oracle(args, case, args.out / f"{case.name}.gcode", "--dump", dump, "--steps", STEPS)
    subprocess.run(["zstd", "-q", "-6", "--rm", "-f", dump], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("what", choices=["references", "app", "dumps"])
    parser.add_argument("corpus", type=pathlib.Path)
    parser.add_argument("out", type=pathlib.Path, nargs="?")
    parser.add_argument("--binary", default=HERE / "build/studio-defined")
    parser.add_argument("--only", default="")
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    if args.what == "dumps":
        if not args.out:
            parser.error("dumps needs a directory for the output")
        args.out.mkdir(parents=True, exist_ok=True)
    work = {"references": references, "app": app, "dumps": dumps}[args.what]
    wanted = args.only.split(",")
    cases = sorted(c for c in (args.corpus / "cases").iterdir() if any(w in c.name for w in wanted))
    good = 0
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        for case, problem in zip(cases, pool.map(lambda case: work(args, case), cases)):
            good += problem is None
            if problem:
                print(f"{case.name}: {problem}", flush=True)
    print(f"{good} of {len(cases)} cases without a difference")
    return 0 if cases and good == len(cases) else 1


if __name__ == "__main__":
    sys.exit(main())

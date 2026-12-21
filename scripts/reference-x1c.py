#!/usr/bin/env python3
"""Recover the offline X1 Carbon 0.4 mm Benchy reference for compare_x1c."""
import argparse
import os
import plistlib
import subprocess
import sys
import tempfile
from pathlib import Path

from studio_x1c import VERSION, checked, prepare, slice_model

STL_SHA256 = "6ab57f1c3f8e86bc3cbd302c6fa6270acf06277c6335454e922419c25d42e97e"
# Pinned after regenerating the matched project. Its four recorded totals
# agree with the historical run. The old file had no recorded byte digest.
GCODE_SHA256 = "f52c732f35d6e0f6bb358f91c757f23157a2168886dbe4e3cec2ceeff0325ba5"


def regenerate(studio, stl, work):
    app = prepare(studio, work)
    model = work / "3DBenchy.stl"
    model.write_bytes(checked(stl, STL_SHA256))

    # Studio can reverse a floating shell on layer 187 with identical inputs.
    # Retry only in new scratch directories. Publish only the pinned bytes.
    for attempt in range(1, 4):
        out = work / str(attempt)
        out.mkdir()
        slice_model(app, work, model, out)
        try:
            return checked(out / "plate_1.gcode", GCODE_SHA256)
        except ValueError as exc:
            if attempt == 3:
                raise
            print(f"{exc}. Retrying Studio.", file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        epilog=(
            "Recorded model totals are 119052.250862 mm of deposited path, "
            "3861.360010 mm of filament, 28730.055787 mm of travel and 2199 retractions. "
            "This tool checks exact SHA-256 against the regenerated listing. "
            "Use compare_x1c --listings to measure another file. Matching totals "
            "alone do not establish byte identity."
        ),
    )
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--reference", type=Path, help="copy an existing pinned .gcode without Studio")
    source.add_argument("--stl", type=Path, help="slice the original 3DBenchy STL offline, up to three attempts")
    parser.add_argument("--studio", type=Path, default=Path("/Applications/BambuStudio.app"),
                        help=f"path to BambuStudio.app {VERSION} for --stl")
    parser.add_argument("output", type=Path, help="new .gcode file, never overwritten")
    args = parser.parse_args()
    output = args.output
    try:
        if output.exists() or output.is_symlink():
            raise FileExistsError(f"Output already exists at {output}")
        output.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=output.parent.resolve()) as directory:
            work = Path(directory)
            if args.reference:
                data = checked(args.reference, GCODE_SHA256)
            else:
                data = regenerate(args.studio, args.stl, work)
            staged = work / "verified.gcode"
            staged.write_bytes(data)
            # Atomic publication on the output filesystem, including a concurrent writer.
            os.link(staged, output)
    except (OSError, ValueError, plistlib.InvalidFileException, subprocess.CalledProcessError) as exc:
        parser.exit(1, f"{parser.prog} failed. {exc}\n")
    print(f"{GCODE_SHA256}  {output}")


if __name__ == "__main__":
    main()


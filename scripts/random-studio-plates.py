#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Writes random plates for `studio_parity --plates`.

random-studio-plates.py CORPUS SEED COUNT > FILE

Each line has two to five small parts of the corpus at places where they do not touch. A seed
always gives the same lines.
"""
import pathlib, random, re, struct, sys

BED = 256
# The printer needs the corner at the front.
LEFT, FRONT = 22, 32
LARGEST = 60
# Bytes of Studio's listing, so that a plate takes seconds. The parts that fetch-corpus.sh gets have
# none, and are all below that.
LONGEST = 6_000_000
# Between two parts. The brims of close ones meet.
GAPS = 2, 5, 16


def bounds(path):
    """Of the vertices, in X and Y."""
    data = path.read_bytes()
    count = struct.unpack_from("<I", data, 80)[0] if len(data) >= 84 else 0
    if len(data) == 84 + 50 * count:
        facets = (struct.unpack_from("<9f", data, 84 + 50 * i + 12) for i in range(count))
        vertices = [facet[i:i + 3] for facet in facets for i in (0, 3, 6)]
    else:
        text = re.findall(rb"vertex\s+(\S+)\s+(\S+)", data)
        vertices = [tuple(map(float, vertex)) for vertex in text]
    return [(min(v[axis] for v in vertices), max(v[axis] for v in vertices)) for axis in (0, 1)]


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    parts = {}
    for case in sorted((pathlib.Path(sys.argv[1]) / "cases").iterdir()):
        listing = case / "reference.gcode"
        if not listing.exists() or listing.stat().st_size <= LONGEST:
            box = bounds(case / "part.stl")
            if all(high - low <= LARGEST for low, high in box):
                parts[case.name] = box
    rng = random.Random(int(sys.argv[2]))
    for _ in range(int(sys.argv[3])):
        plate, taken, gap = [], [], rng.choice(GAPS)
        while len(plate) < 2 or len(plate) < 5 and rng.random() < .7:
            name = rng.choice(list(parts))
            decimals = rng.randint(0, 5)
            place, room = [], []
            for (low, high), first in zip(parts[name], (LEFT, FRONT)):
                at = round(rng.uniform(first, BED - 6 - (high - low)) - low, decimals)
                place.append(f"{at:.{decimals}f}")
                room.append((at + low, at + high + gap))
            if all(any(a[1] < b[0] or b[1] < a[0] for a, b in zip(room, other)) for other in taken):
                plate.append(f"{name}@{','.join(place)}")
                taken.append(room)
        print(*plate)


main()

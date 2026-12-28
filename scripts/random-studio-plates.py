#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Writes random plates for `studio_parity --plates`.

random-studio-plates.py CORPUS SEED COUNT [--by-object] > FILE

Each line has two to five small parts of the corpus at places where they do not touch. With
--by-object the print head can also pass between them, so that they can be printed one after
another. A seed always gives the same lines.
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
# The head of the X1 Carbon reaches 68 mm to each side, and a brim can go around both parts. A
# finished part has to fit below the rods.
REACH, RODS = 84, 33


def bounds(path):
    """Of the vertices, in X, Y and Z."""
    data = path.read_bytes()
    count = struct.unpack_from("<I", data, 80)[0] if len(data) >= 84 else 0
    if len(data) == 84 + 50 * count:
        facets = (struct.unpack_from("<9f", data, 84 + 50 * i + 12) for i in range(count))
        vertices = [facet[i:i + 3] for facet in facets for i in (0, 3, 6)]
    else:
        text = re.findall(rb"vertex\s+(\S+)\s+(\S+)", data)
        vertices = [tuple(map(float, vertex)) for vertex in text]
    return [(min(v[axis] for v in vertices), max(v[axis] for v in vertices)) for axis in (0, 1, 2)]


def main():
    by_object = sys.argv[4:] == ["--by-object"]
    if len(sys.argv) != 4 + by_object:
        sys.exit(__doc__)
    parts = {}
    for case in sorted((pathlib.Path(sys.argv[1]) / "cases").iterdir()):
        listing = case / "reference.gcode"
        if not listing.exists() or listing.stat().st_size <= LONGEST:
            *box, (bottom, top) = bounds(case / "part.stl")
            fits = not by_object or top - bottom <= RODS
            if fits and all(high - low <= LARGEST for low, high in box):
                parts[case.name] = box
    rng = random.Random(int(sys.argv[2]))
    for _ in range(int(sys.argv[3])):
        plate, taken, gap = [], [], REACH if by_object else rng.choice(GAPS)
        tries = 0
        while len(plate) < 2 or len(plate) < 5 and rng.random() < .7:
            tries += 1
            if tries > 1000:
                # Nothing fits beside the first ones.
                plate, taken, tries = [], [], 0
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

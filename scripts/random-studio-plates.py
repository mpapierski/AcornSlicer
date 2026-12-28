#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Writes random plates for `studio_parity --plates`.

random-studio-plates.py CORPUS SEED COUNT [--by-object] > FILE

Each line has some small parts of the corpus at places where they do not touch. With --by-object
they can also be printed one after another, by Studio's rule for the X1 Carbon: a third of the
plates has flat parts that are close to each other, and the others also have parts that are higher
than the rods. A seed always gives the same lines.
"""
import math, pathlib, random, re, struct, sys

BED = 256
# The printer needs the corner at the front.
LEFT, FRONT = 22, 32
LARGEST = 60
# Bytes of Studio's listing, so that a plate takes seconds. The parts that fetch-corpus.sh gets have
# none, and are all below that.
LONGEST = 6_000_000
# Between two parts. The brims of close ones meet.
GAPS = 2, 5, 16
# Of the X1 Carbon: how far the head reaches around the nozzle, how far the nozzle stands out of it,
# how high the rods and the lid are above its tip, and how far the rods are away from it in Y.
HEAD, NOZZLE, RODS, LID, BESIDE = 68, 4.2, 34, 90, 33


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


def fits(parts):
    """Whether the X1 Carbon can print them one after another. Studio measures between the convex
    hulls. These are boxes, so that some plates are missing here that it accepts."""
    for later, (*room, _) in enumerate(parts):
        for *other, height in parts[:later]:
            x, y = (max(a[0] - b[1], b[0] - a[1], 0) for a, b in zip(room, other))
            if math.hypot(x, y) < HEAD or height > (RODS if y <= BESIDE else LID):
                return False
    return True


def one_by_one(rng, parts):
    """Two to four parts in the order in which they are printed."""
    flat = [name for name, (*_, height) in parts.items() if height < NOZZLE]
    tall = [name for name, (*_, height) in parts.items() if RODS < height <= LID]
    while True:
        # Between flat parts there only has to be room for the nozzle.
        close, gap = len(flat) > 1 and rng.random() < 1 / 3, rng.choice(GAPS[1:])
        plate, taken = [], []
        for _ in range(rng.randint(2, 4)):
            for _ in range(100):
                name = rng.choice(flat if close else tall if tall and rng.random() < .2 else list(parts))
                *box, height = parts[name]
                ends = [(LEFT, BED - 6), (FRONT, BED - 6)]
                if close and taken:
                    # Beside the first one.
                    ends = [(max(end[0], low - 40), min(end[1], high + 40))
                            for end, (low, high) in zip(ends, taken[0])]
                if any(high - low > last - first for (low, high), (first, last) in zip(box, ends)):
                    continue
                at = [round(rng.uniform(first, last - (high - low)) - low, 3)
                      for (low, high), (first, last) in zip(box, ends)]
                room = [(by + low, by + high) for by, (low, high) in zip(at, box)]
                apart = all(any(a[0] >= b[1] + gap or b[0] >= a[1] + gap for a, b in zip(room, other))
                            for other in taken)
                if apart and (close or fits([*taken, (*room, height)])):
                    plate.append(f"{name}@{at[0]:.3f},{at[1]:.3f}")
                    taken.append((*room, height))
                    break
        if len(plate) > 1:
            return plate


def main():
    by_object = sys.argv[4:] == ["--by-object"]
    if len(sys.argv) != 4 + by_object:
        sys.exit(__doc__)
    parts = {}
    for case in sorted((pathlib.Path(sys.argv[1]) / "cases").iterdir()):
        listing = case / "reference.gcode"
        if not listing.exists() or listing.stat().st_size <= LONGEST:
            *box, (bottom, top) = bounds(case / "part.stl")
            if all(high - low <= LARGEST for low, high in box):
                parts[case.name] = (*box, top - bottom) if by_object else box
    rng = random.Random(int(sys.argv[2]))
    for _ in range(int(sys.argv[3])):
        if by_object:
            print(*one_by_one(rng, parts))
            continue
        plate, taken, gap = [], [], rng.choice(GAPS)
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

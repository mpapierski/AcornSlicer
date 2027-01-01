#!/usr/bin/env python3
# /// script
# requires-python = ">=3.10"
# dependencies = ["shapely>=2.1,<3", "numpy>=1.26,<3"]
# ///
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Finds lines without support in listings for the X1 Carbon, with nothing of the code that wrote them.

uv run scripts/check-x1c-islands.py LISTING...

LISTING is ours or Bambu Studio's, or a plate with one. Our own checks block the export if something
on a layer starts in the air or reaches too far out, or if a line is over air for too long, and they
warn of bridges whose lines end in the air. This measures the same from the lines in the listing, so
that it tells whether those checks are right: exports.txt of studio_parity has what they say to the
parts of the corpus. An island that got no line at all is not in a listing, so this cannot find it.
Fails if something would block the export.
"""
import argparse, math, pathlib, sys, zipfile

import numpy as np
import shapely as sh

# What our checks allow, in millimetres.
REACH = 3
LONGEST = {"wall": 19, "fill": 14}
BRIDGES = "Bridge", "Internal bridge"


def arc(start, end, words, ccw):
    """Points between the ends, so that no chord is more than 0.001 mm away from the arc."""
    i, j = words.get("I", 0), words.get("J", 0)
    ox, oy = start[0] + i, start[1] + j
    radius = math.hypot(i, j)
    if radius <= 0 or "R" in words:
        raise ValueError("Expected an arc with I and J")
    a = math.atan2(-j, -i)
    b = math.atan2(end[1] - oy, end[0] - ox)
    sign = 1 if ccw else -1
    angle = sign * ((sign * (b - a)) % math.tau or math.tau)
    n = math.ceil(abs(angle) / min(0.2, math.sqrt(0.008 / radius)))
    for k in range(1, n):
        t = a + angle * k / n
        yield ox + radius * math.cos(t), oy + radius * math.sin(t)


def layers(text):
    """The lines of each layer, with width and role: from the first layer on to the end of the model."""
    lines = None
    xy = (None, None)
    width = role = None
    absolute = relative_e = False
    for command in text.splitlines():
        if command == "; CHANGE_LAYER":
            if lines is not None:
                yield lines
            lines = []
            continue
        if command.startswith("; FEATURE: "):
            role = command.removeprefix("; FEATURE: ").strip()
            if role == "Custom" and lines is not None:
                yield lines
                return
        if command.startswith("; LINE_WIDTH: "):
            width = float(command.removeprefix("; LINE_WIDTH: "))
        parts = command.partition(";")[0].split()
        if not parts:
            continue
        code = parts[0]
        if code in ("G90", "G91"):
            absolute = code == "G90"
        if code in ("M82", "M83"):
            relative_e = code == "M83"
        if code not in ("G0", "G1", "G2", "G3"):
            if lines is not None and code in ("G20", "G18", "G19", "G92", "G90.1"):
                raise ValueError(f"Cannot read {command}")
            continue
        words = {w[0]: float(w[1:]) for w in parts[1:] if w[0] in "XYIJER" and len(w) > 1}
        end = tuple(words.get(axis, xy[k]) for k, axis in enumerate("XY"))
        if not absolute:
            if lines is not None:
                raise ValueError("Relative X and Y in the model")
            xy = (None, None)
            continue
        curved = code in ("G2", "G3")
        if lines is not None and words.get("E", 0) > 0 and (end != xy or curved):
            if not relative_e or not width or not role or None in xy or None in end:
                raise ValueError(f"Not known where or how wide {command} prints")
            between = arc(xy, end, words, code == "G3") if curved else ()
            lines.append((sh.LineString([xy, *between, end]), width, role))
        xy = end
    raise ValueError("No model, or no end of it")


def islands(current, previous):
    """Places of the islands that nothing below touches, and how far the others reach beyond what they touch."""
    paths, widths = (np.array(column) for column in list(zip(*current))[:2])
    index = sh.STRtree(paths)

    def contacts(other, sizes):
        a, b = index.query(other, predicate="dwithin", distance=(sizes + widths.max()) / 2)
        # Lines that only touch have no area in common.
        mask = sh.distance(other[a], paths[b]) < (sizes[a] + widths[b]) / 2 - 1e-8
        return a[mask], b[mask]

    parent = list(range(len(paths)))

    def root(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    for a, b in zip(*contacts(paths, widths)):
        if a < b:
            parent[root(a)] = root(b)
    roots = np.array([root(i) for i in range(len(paths))])
    other, sizes = (np.array(column) for column in list(zip(*previous))[:2])
    a, b = contacts(other, sizes)
    detached, reach = [], 0.0
    for island in np.unique(roots):
        lines = paths[roots == island]
        below = other[np.unique(a[roots[b] == island])]
        if len(below):
            hull = sh.convex_hull(sh.multilinestrings(below))
            reach = max(reach, float(sh.distance(sh.points(sh.get_coordinates(lines)), hull).max()))
        else:
            detached.append(lines[0].coords[0])
    return detached, reach


def longest_over_air(current, previous):
    """Looks every 0.04 mm for something below. Walls that follow each other are one line."""
    paths, widths, roles = map(np.asarray, zip(*current))
    other, sizes = (np.array(column) for column in list(zip(*previous))[:2])
    length = sh.length(paths)
    counts = np.maximum(1, np.ceil(length / 0.04).astype(int))
    end = counts.cumsum()
    start = end - counts
    ids = np.repeat(np.arange(len(paths)), counts)
    fractions = (np.arange(len(ids)) - start[ids] + 0.5) / counts[ids]
    points = sh.line_interpolate_point(paths[ids], fractions, normalized=True)
    a, b = sh.STRtree(other).query(points, predicate="dwithin", distance=(widths[ids] + sizes.max()) / 2)
    near = sh.distance(points[a], other[b]) < (widths[ids[a]] + sizes[b]) / 2 - 1e-8
    contact = np.zeros(len(ids), dtype=bool)
    contact[a[near]] = True
    lengths = np.r_[0, np.cumsum((length / counts)[ids])]
    longest = dict.fromkeys(LONGEST, 0.0)
    i = 0
    while i < len(paths):
        begin = i
        wall = roles[i].endswith("wall")
        if wall:
            while (i + 1 < len(paths) and roles[i + 1].endswith("wall")
                   and paths[i].coords[-1] != paths[begin].coords[0]
                   and paths[i].coords[-1] == paths[i + 1].coords[0]):
                i += 1
        lo, hi = start[begin], end[i]
        hits = np.flatnonzero(contact[lo:hi]) + lo
        if not len(hits):
            gap = lengths[hi] - lengths[lo]
        else:
            head = lengths[hits[0]] - lengths[lo]
            tail = lengths[hi] - lengths[hits[-1] + 1]
            # A closed wall can start in the middle of a gap.
            closed = wall and paths[i].coords[-1] == paths[begin].coords[0]
            gap = max(head + tail if closed else max(head, tail),
                      (lengths[hits[1:]] - lengths[hits[:-1] + 1]).max(initial=0))
        kind = "wall" if wall else "fill"
        longest[kind] = max(longest[kind], float(gap))
        i += 1
    return longest


def bridges_in_the_air(current, previous):
    """How many moves of bridges have an end that neither the layer below nor a wall before them holds.

    An arc is one move here. Our check counts the lines that it was made of.
    """
    support = list(previous)
    below = None
    missed = 0
    for path, width, role in current:
        if role.lower().endswith("wall"):
            support.append((path, width, role))
            below = None
        if role not in BRIDGES:
            continue
        if below is None:
            below = np.array([line[0] for line in support])
            radii = np.array([line[1] for line in support]) / 2
        ends = (sh.Point(path.coords[end]) for end in (0, -1))
        missed += any((sh.distance(below, end) - radii).min() >= width / 2 - 1e-8 for end in ends)
    return missed


def examine(path):
    """What blocks the export, by kind: layer and size. And the moves of bridges that end in the air."""
    if zipfile.is_zipfile(path):
        with zipfile.ZipFile(path) as archive:
            text = archive.read("Metadata/plate_1.gcode").decode()
    else:
        text = path.read_text()
    found, missed, previous = {}, 0, None
    for number, current in enumerate(layers(text), 1):
        if not current:
            raise ValueError(f"No lines on layer {number}")
        if previous is not None:
            detached, reach = islands(current, previous)
            if detached:
                found.setdefault("islands in the air", []).append((number, len(detached)))
            if reach > REACH + 1e-8:
                found.setdefault("mm of reach", []).append((number, reach))
            for kind, length in longest_over_air(current, previous).items():
                if length > LONGEST[kind]:
                    found.setdefault(f"mm of a {kind} over air", []).append((number, length))
            missed += bridges_in_the_air(current, previous)
        previous = current
    return found, missed


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("listings", type=pathlib.Path, nargs="+", metavar="LISTING")
    blocked = 0
    for path in parser.parse_args().listings:
        found, missed = examine(path)
        blocked += bool(found)
        for what, where in found.items():
            layer, size = where[0]
            more = f", and more on {len(where) - 1} other layers" if len(where) > 1 else ""
            print(f"{path.stem} · {size:.5g} {what} on layer {layer}{more}", flush=True)
        if missed:
            print(f"{path.stem} · {missed} moves of bridges have an end without support", flush=True)
        if not found and not missed:
            print(f"{path.stem} · nothing", flush=True)
    return int(blocked > 0)


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Makes more parts for `studio_parity --parts all --explore`.

more-studio-parts.py CORPUS STUDIO SEED COUNT DIR

DIR/cases gets shapes at the limits of what a nozzle can print, the models in STUDIO, a checkout
of Bambu Studio's source, and COUNT of these models and of the parts of CORPUS, but turned, tilted,
upside down or stretched. A seed always gives the same ones for the same models.
"""
import math, pathlib, random, re, shutil, struct, sys

# Facets of a model that is turned, so that a print takes seconds.
LARGEST = 18_000
# Millimetres, for the same reason, in X, Y and Z.
ROOM = 150, 150, 60


def read(path):
    """The facets of a binary STL or an OBJ, none if it is another file."""
    data = path.read_bytes()
    if path.suffix == ".obj":
        vertices, facets = [], []
        for line in data.decode().splitlines():
            kind, *words = line.split() or [""]
            if kind == "v":
                vertices.append(tuple(map(float, words[:3])))
            elif kind == "f":
                corners = [int(word.split("/")[0]) for word in words]
                corners = [vertices[i - 1 if i > 0 else i] for i in corners]
                facets += [(corners[0], *corners[i:i + 2]) for i in range(1, len(corners) - 1)]
        return facets
    count = struct.unpack_from("<I", data, 80)[0] if len(data) >= 84 else 0
    if len(data) != 84 + 50 * count:
        return []
    return [(v[:3], v[3:6], v[6:]) for v in (f[3:12] for f in struct.iter_unpack("<12fH", data[84:]))]


def write(path, facets):
    path.parent.mkdir(parents=True)
    with path.open("wb") as file:
        file.write(bytes(80) + struct.pack("<I", len(facets)))
        for a, b, c in facets:
            file.write(struct.pack("<12fH", 0, 0, 0, *a, *b, *c, 0))


def box(x0, y0, z0, x1, y1, z1):
    p = [(x, y, z) for z in (z0, z1) for y in (y0, y1) for x in (x0, x1)]
    sides = (0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)
    return [t for a, b, c, d in sides for t in ((p[a], p[b], p[c]), (p[a], p[c], p[d]))]


def round_body(profile, sides=48, x=0, y=0):
    """Around the Z axis, from pairs of a radius and a height, from bottom to top."""
    def ring(radius, z):
        turns = [2 * math.pi * i / sides for i in range(sides)]
        return [(x + radius * math.cos(a), y + radius * math.sin(a), z) for a in turns]
    facets = []
    (radius, z), *rest = profile
    below = ring(radius, z)
    if radius > 0:
        facets += [((x, y, z), below[(i + 1) % sides], below[i]) for i in range(sides)]
    for above_radius, above_z in rest:
        above = ring(above_radius, above_z)
        for i in range(sides):
            j = (i + 1) % sides
            if radius > 0:
                facets.append((below[i], below[j], above[j]))
            if above_radius > 0:
                facets.append((below[i], above[j], above[i]))
        below, radius, z = above, above_radius, above_z
    if radius > 0:
        facets += [((x, y, z), below[i], below[(i + 1) % sides]) for i in range(sides)]
    return facets


def inside_out(facets):
    return [(a, c, b) for a, b, c in facets]


def limits():
    """Thin, tiny, tall, wide and broken shapes."""
    block = box(-10, -10, 0, 10, 10, 5)
    out = {
        "rod": round_body([(2.5, 0), (2.5, 120)]),
        "wide": box(-115, -115, 0, 115, 115, .8),
        "far": box(-60, -60, 0, -50, -50, 4) + box(50, 50, 0, 60, 60, 8),
        "floating": box(-10, -10, 0, 10, 10, 3) + box(-5, -5, 6, 5, 5, 9),
        "floating-beside": box(-10, -10, 0, 10, 10, 3) + box(15, -5, 6, 25, 5, 9),
        "gap-layer": box(-10, -10, 0, 10, 10, 3) + box(-10, -10, 3.2, 10, 10, 6),
        "overlap": block + box(-3, -3, 2, 12, 3, 8),
        "nested": box(-10, -10, 0, 10, 10, 10) + inside_out(box(-6, -6, 3, 6, 6, 7)),
        "inverted": inside_out(block),
        "open-top": block[:2] + block[4:],
        "spikes": box(-20, -20, 0, 20, 20, 2) + [
            facet for i in range(5)
            for facet in round_body([(1 + .3 * i, 2), (0, 6 + i * .77)], 24, -12 + 6 * i, 3 * (-1)**i)],
        "many-towers": [
            facet for i in range(7) for j in range(7)
            for facet in round_body([(.8 + .05 * i, 0), (.8 + .05 * j, 3 + .37 * i)], 12, 5 * i - 15, 5 * j - 15)],
    }
    for w in .03, .07, .09, .12, .2, .35, .5:
        plate = box(-15, -15, 0, 15, 15, 3)
        out[f"needle-{w}"] = plate + box(2 - w / 2, 3 - w / 2, 3, 2 + w / 2, 3 + w / 2, 6.03)
        out[f"needle-in-{w}"] = plate + box(2 - w / 2, 3 - w / 2, 2.5, 2 + w / 2, 3 + w / 2, 4.5)
    for r in .02, .05, .08, .12, .16, .2, .25, .32:
        out[f"neck-{r}"] = round_body([(8, 0), (r, 8.05), (8, 16.1)])
        out[f"long-neck-{r}"] = round_body([(8, 0), (r, 6), (r, 7.3), (8, 14)])
        out[f"foot-{r}"] = round_body([(r, 0), (r, .7), (6, 5), (6, 9)])
        out[f"long-foot-{r}"] = round_body([(r, 0), (r, 1.7), (6, 5), (6, 9)])
        out[f"tip-{r}"] = round_body([(9, 0), (9, 2), (r, 12), (r, 13.1)])
    for h in .15, .2, .25, .3, .31, .4, .5, .55, .8, 1.05:
        out[f"sheet-{h}"] = box(-20, -10, 0, 20, 10, h)
    for w in .1, .2, .3, .35, .4, .42, .45, .5, .6, .7, .8, .9, 1, 1.2, 1.3, 1.6, 1.7, 2.1:
        out[f"fin-{w}"] = box(-10, -w / 2, 0, 10, w / 2, 5)
        out[f"fin-on-{w}"] = box(-12, -8, 0, 12, 8, 1) + box(-10, -w / 2, 1, 10, w / 2, 5)
    for w in .5, 1, 2, 3, 4, 5:
        out[f"cube-{w}"] = box(-w / 2, -w / 2, 0, w / 2, w / 2, w)
    return {f"limit-{name}": facets for name, facets in out.items()}


def changed(facets, rng):
    """What is done to the facets, and the result."""
    kind = rng.choice(["tilted", "tilted", "turned", "upended", "stretched"])
    if kind == "tilted":
        turn = [rng.gauss(0, 1) for _ in range(4)]
    elif kind == "turned":
        half = rng.uniform(0, math.pi)
        turn = [math.cos(half), 0, 0, math.sin(half)]
    elif kind == "upended":
        turn = rng.choice([[0, 1, 0, 0], [1, 1, 0, 0], [1, 0, 1, 0], [1, -1, 0, 0]])
    else:
        turn = [1, 0, 0, 0]
    length = math.sqrt(sum(c * c for c in turn))
    w, x, y, z = (c / length for c in turn)
    scale = [rng.uniform(.6, 1.7) for _ in range(3)] if kind == "stretched" else [rng.uniform(.8, 1.25)] * 3
    rows = [
        (1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)),
        (2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)),
        (2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)),
    ]
    rows = [[factor * by for factor, by in zip(row, scale)] for row in rows]
    vertices = [[a * v[0] + b * v[1] + c * v[2] for a, b, c in rows] for facet in facets for v in facet]
    low, high = ([edge(v[axis] for v in vertices) for axis in range(3)] for edge in (min, max))
    shrink = max(1, *((b - a) / room for a, b, room in zip(low, high, ROOM)))
    middle = (low[0] + high[0]) / 2, (low[1] + high[1]) / 2, low[2]
    vertices = [tuple((c - m) / shrink for c, m in zip(v, middle)) for v in vertices]
    return kind, list(zip(*[iter(vertices)] * 3))


def main():
    if len(sys.argv) != 6:
        sys.exit(__doc__)
    corpus, studio, target = (pathlib.Path(sys.argv[i]) for i in (1, 2, 5))
    seed, count = int(sys.argv[3]), int(sys.argv[4])
    out = target / "cases"
    out.mkdir(parents=True)
    for name, facets in limits().items():
        write(out / name / "part.stl", facets)

    parts = {case.name: case / "part.stl" for case in sorted((corpus / "cases").iterdir())}
    known = {path.read_bytes() for path in parts.values()}
    models = [path for suffix in ("stl", "obj") for path in studio.rglob(f"*.{suffix}")]
    for path in sorted(models):
        if path.read_bytes() in known:
            continue
        name = "studio-" + re.sub("[^a-z0-9]+", "-", path.stem.lower()).strip("-")
        if path.suffix == ".obj":
            write(out / name / "part.stl", read(path))
        else:
            (out / name).mkdir()
            shutil.copyfile(path, out / name / "part.stl")
        parts[name] = out / name / "part.stl"
    if len(parts) == len(known):
        sys.exit(f"No models in {studio}")

    small = {name: facets for name, path in parts.items() if 0 < len(facets := read(path)) <= LARGEST}
    for number in range(count):
        rng = random.Random(f"{seed} {number}")
        name = rng.choice(sorted(small))
        kind, facets = changed(small[name], rng)
        write(out / f"random-{number:04}-{kind}-{name}" / "part.stl", facets)


main()

#!/usr/bin/env python3
# /// script
# requires-python = ">=3.10"
# dependencies = ["shapely>=2.1,<3", "numpy>=1.26,<3"]
# ///
"""Measure nominal bead contact in tagged, single-filament X1C listings.

Read only the model between CHANGE_LAYER and the final Custom section.
Assume millimetres, absolute XY, relative E and XY arcs with relative IJ.
This does not simulate the firmware or check adhesion.
"""
import argparse
import json
import math
import zipfile
from collections import Counter
from pathlib import Path

import numpy as np
import shapely as sh


def arc(start, end, words, ccw):
    """Tessellate at a maximum nominal chord error of 0.001 mm."""
    i, j = words.get("I", 0), words.get("J", 0)
    ox, oy = start[0] + i, start[1] + j
    radius = math.hypot(i, j)
    if radius <= 0 or "R" in words:
        raise ValueError("Expected relative I/J arc")
    a = math.atan2(-j, -i)
    b = math.atan2(end[1] - oy, end[0] - ox)
    sign = 1 if ccw else -1
    angle = sign * ((sign * (b - a)) % math.tau or math.tau)
    n = math.ceil(abs(angle) / min(0.2, math.sqrt(0.008 / radius)))
    for k in range(1, n):
        t = a + angle * k / n
        yield ox + radius * math.cos(t), oy + radius * math.sin(t)


def layers(text):
    strokes = None
    xy = (None, None)
    width = role = feed = None
    absolute = relative_e = False
    for line in text.splitlines():
        if line == "; CHANGE_LAYER":
            if strokes is not None:
                yield strokes
            strokes = []
            continue
        if line.startswith("; FEATURE: "):
            role = line.removeprefix("; FEATURE: ").strip()
            if role == "Custom" and strokes is not None:
                yield strokes
                return
        if line.startswith("; LINE_WIDTH: "):
            width = float(line.removeprefix("; LINE_WIDTH: "))
        parts = line.partition(";")[0].split()
        if not parts:
            continue
        code = parts[0]
        if code in ("G90", "G91"):
            absolute = code == "G90"
        if code in ("M82", "M83"):
            relative_e = code == "M83"
        if code not in ("G0", "G1", "G2", "G3"):
            if strokes is not None and code in ("G20", "G18", "G19", "G92", "G90.1"):
                raise ValueError(f"Unexpected mode or position change at {line}")
            continue
        words = {w[0]: float(w[1:]) for w in parts[1:] if w[0] in "XYIJERF" and len(w) > 1}
        feed = words.get("F", feed)
        end = tuple(words.get(axis, xy[k]) for k, axis in enumerate("XY"))
        if not absolute:
            if strokes is not None:
                raise ValueError("Relative XY in model")
            xy = (None, None)
            continue
        curved = code in ("G2", "G3")
        if strokes is not None and words.get("E", 0) > 0 and (end != xy or curved):
            if (not relative_e or not width or width <= 0 or not math.isfinite(width)
                    or not role or role == "Custom" or None in xy or None in end
                    or not feed or feed <= 0 or not math.isfinite(feed)):
                raise ValueError(f"Incomplete deposition state at {line}")
            mid = arc(xy, end, words, code == "G3") if curved else ()
            strokes.append((sh.LineString([xy, *mid, end]), width, role, feed / 60))
        xy = end
    raise ValueError("Missing model or end of model")


def analyze(number, current, previous, enforce_tags=False):
    if not current:
        raise ValueError(f"No deposition on layer {number}")
    paths, widths, roles, speeds = zip(*current)
    paths, widths = np.array(paths), np.array(widths)
    index = sh.STRtree(paths)

    def contacts(other, sizes):
        a, b = index.query(other, predicate="dwithin", distance=(sizes + widths.max()) / 2)
        # Exclude zero-area tangencies, allowing for decimal roundoff.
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
    groups = np.unique(roots)
    detached, reach, unsupported, wall_speeds = [], 0.0, Counter(), Counter()
    unsupported_walls = 0
    if previous is not None:
        other, sizes, _, _ = zip(*previous)
        other = np.array(other)
        a, b = contacts(other, np.array(sizes))
        touching = np.zeros(len(paths), dtype=bool)
        touching[b] = True
        for i in np.flatnonzero(~touching):
            unsupported[roles[i]] += paths[i].length
            if roles[i].lower().endswith("wall"):
                if enforce_tags and roles[i] != "Overhang wall":
                    raise ValueError(f"Unmarked unsupported wall on layer {number}")
                wall_speeds[speeds[i]] += paths[i].length
                unsupported_walls += 1
        for group in groups:
            selected = paths[roots == group]
            prior = other[np.unique(a[roots[b] == group])]
            if not len(prior):
                detached.append(list(selected[0].coords[0]))
                continue
            hull = sh.convex_hull(sh.multilinestrings(prior))
            vertices = sh.points(sh.get_coordinates(selected))
            reach = max(reach, float(sh.distance(vertices, hull).max()))
    return dict(layer=number, deposits=len(paths), groups=len(groups), detached=detached,
                unsupported_wall_moves=unsupported_walls,
                reach_mm=reach, moves_without_contact_mm=unsupported,
                wall_mm_by_speed_without_contact=wall_speeds)


def check_walls(number, current, previous, offset, limits, settings):
    """Check wall rates, including free intervals inside longer moves.

    Sample the actual XY strokes every 0.08 mm or less. This is separate
    from the slicer's analytic capsule intersections. Allow 1.5 microns
    for rounding the two centerlines to integer microns.
    """
    wall = np.array([role.lower().endswith("wall") for _, _, role, _ in current])
    if not wall.any():
        return 0., 0., 0.
    paths, widths, roles, speeds = map(np.asarray, zip(*current))
    other, sizes, _, _ = map(np.asarray, zip(*previous))
    tree = sh.STRtree(other)
    ids = np.flatnonzero(wall)
    length = sh.length(paths)
    count = np.ceil(length[ids] / 0.08).astype(int).clip(1)
    start = count.cumsum() - count
    group = np.repeat(np.arange(len(ids)), count)
    index = ids[group]
    fractions = (np.arange(len(index)) - start[group] + 0.5) / count[group]
    points = sh.line_interpolate_point(paths[index], fractions, normalized=True)

    def supported(points, width, tolerance):
        a, b = tree.query(points, predicate="dwithin", distance=(width + sizes.max()) / 2 + tolerance)
        near = sh.distance(points[a], other[b]) < (width[a] + sizes[b]) / 2 + tolerance
        result = np.zeros(len(points), dtype=bool)
        result[a[near]] = True
        return result

    air = ~supported(points, widths[index], 0.0015)
    free = np.add.reduceat(air, start) * length[ids] / count
    unbridged = 0.
    if settings:
        cap = settings["overhang_wall_mm_s"]
        bands = settings["overhang_bands_mm_s"]
        for i, gap in zip(ids, free):
            entry = limits.pop(offset + i, None)
            label = f"layer {number}, deposit {offset + i}"
            if entry is None:
                if roles[i] == "Overhang wall" or (gap > 0 and cap and speeds[i] > cap + 1e-8):
                    raise ValueError(f"Unclassified free wall at {label}")
                unbridged += gap
                continue
            band, requested = entry
            if (roles[i] == "Overhang wall") != (band in ("span", "free")):
                raise ValueError(f"Wrong wall feature at {label}")
            if band == "span":
                # Require a straight gap and two continuous shoulders. At
                # each shoulder, check both this layer and lower material.
                line, width = paths[i], widths[i]
                if (len(line.coords) != 2 or gap < length[i] - 0.002
                        or gap < 2 * width - 0.002):
                    raise ValueError(f"Invalid straight gap at {label}")
                p, q = np.array(line.coords)
                axis = (q - p) / length[i]
                step = np.linspace(0.05, 1.98, 20)[:, None] * width * axis
                shoulders = sh.points(np.vstack([p - step, q + step]))
                if not supported(shoulders, np.full(len(shoulders), width), 0.0015).all():
                    raise ValueError(f"Missing support below span landings at {label}")
                # Follow both shoulders in actual deposit order. An unrelated
                # nearby wall must not count as part of the same straight run.
                for direction, origin in [(-1, p), (1, q)]:
                    k, end, reaches = i, origin, 0.
                    while reaches < 2 * width - 0.002:
                        k += direction
                        if not 0 <= k < len(wall) or not wall[k] or widths[k] != width:
                            raise ValueError(f"Missing span shoulder at {label}")
                        coords = np.array(paths[k].coords)[::direction]
                        if len(coords) != 2 or not np.array_equal(end, coords[0]):
                            raise ValueError(f"Interrupted span shoulder at {label}")
                        end = coords[1]
                        v = end - origin
                        along = direction * (v @ axis)
                        if (along <= reaches
                                or np.linalg.norm(v - direction * along * axis)
                                * min(1., (2 * width - 0.002) / along) > 0.003):
                            raise ValueError(f"Bent span shoulder at {label}")
                        reaches = along
                ceiling = settings["bridge_mm_s"]
            elif band == "free":
                ceiling = cap
            else:
                if not isinstance(band, int) or not 1000 <= band <= 4000:
                    raise ValueError(f"Bad partial overhang degree at {label}")
                normal = settings["wall_mm_s"]
                if roles[i] == "Inner wall":
                    normal = settings["inner_wall_mm_s"] or normal
                rates = [min(v or normal, normal) for v in bands]
                k, f = divmod(band - 1000, 1000)
                ceiling = (rates[k] * (1000 - f) + rates[min(3, k + 1)] * f) // 1000
                if requested != ceiling:
                    raise ValueError(f"Wrong interpolated speed at {label}")
            if band != "span":
                unbridged += gap
                if gap > 0:
                    ceiling = min(cap, ceiling)
            if requested > ceiling or speeds[i] > requested + 1e-8:
                raise ValueError(f"Excessive wall speed at {label}")
    # Fixed reference for comparing the same X1C material across runs.
    above = free[speeds[ids] > 10 + 1e-8].sum()
    return float(free.sum()), float(unbridged), float(above)


def free_spans(current, previous):
    """Sample along each stroke, joining contiguous wall moves across seams."""
    paths, widths, roles, _ = map(np.asarray, zip(*current))
    other, sizes, _, _ = map(np.asarray, zip(*previous))
    length = sh.length(paths)
    counts = np.maximum(1, np.ceil(length / 0.04).astype(int))
    end = counts.cumsum()
    start = end - counts
    ids = np.repeat(np.arange(len(paths)), counts)
    fractions = (np.arange(len(ids)) - start[ids] + 0.5) / counts[ids]
    points = sh.line_interpolate_point(paths[ids], fractions, normalized=True)
    a, b = sh.STRtree(other).query(points, predicate="dwithin",
                                  distance=(widths[ids] + sizes.max()) / 2)
    near = sh.distance(points[a], other[b]) < (widths[ids[a]] + sizes[b]) / 2 - 1e-8
    contact = np.zeros(len(ids), dtype=bool)
    contact[a[near]] = True
    lengths = np.r_[0, np.cumsum((length / counts)[ids])]
    maxima = {"wall": 0.0, "line": 0.0}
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
        # Consecutive contact samples delimit one gap. A closed loop
        # can begin in the middle of the unsupported part.
        hits = np.flatnonzero(contact[lo:hi]) + lo
        if not len(hits):
            gap = lengths[hi] - lengths[lo]
        else:
            head = lengths[hits[0]] - lengths[lo]
            tail = lengths[hi] - lengths[hits[-1] + 1]
            closed = wall and paths[i].coords[-1] == paths[begin].coords[0]
            gap = max(head + tail if closed else max(head, tail),
                      (lengths[hits[1:]] - lengths[hits[:-1] + 1]).max(initial=0))
        key = "wall" if wall else "line"
        maxima[key] = max(maxima[key], float(gap))
        i += 1
    return maxima


def listing(path):
    if path.suffix == ".gcode":
        return path.read_text()
    with zipfile.ZipFile(path) as archive:
        return archive.read("Metadata/plate_1.gcode").decode()


def deposits(strokes):
    """Compare local routing variants, retaining multiplicity and wall winding."""
    counts = Counter()
    for path, width, role, _ in strokes:
        xy = tuple(path.coords)
        if not role.lower().endswith("wall"):
            xy = min(xy, xy[::-1])
        counts[role, width, xy] += 1
    return counts


def bridge_contacts(current, previous):
    """Test both ends of each deposited move, including interior turns.

    The support set is all deposits below plus already printed walls here.
    Never count an adjacent segment of the same chain as a landing. The
    reader tessellates supporting IJ arcs to 1 µm nominal chord error.
    """
    available = list(previous)
    support = None
    moves = misses = 0
    gaps = {}
    for stroke in current:
        path, width, role, _ = stroke
        if role.lower().endswith("wall"):
            available.append(stroke)
            support = None
        if role not in ("Bridge", "Internal bridge"):
            continue
        if support is None:
            support = np.array([s[0] for s in available])
            radii = np.array([s[1] for s in available]) / 2
        moves += 1
        missed = False
        for endpoint in (path.coords[0], path.coords[-1]):
            clearance = sh.distance(support, sh.Point(endpoint)) - radii - width / 2
            nearest = int(clearance.argmin())
            gap = float(clearance[nearest])
            if gap >= -1e-8:
                # Count a shared corner once, but retain both affected moves.
                missed = True
                gaps[endpoint] = max(gap, gaps.get(endpoint, 0.))
        misses += missed
    return dict(moves=moves, missed_moves=misses,
                gaps=[dict(xy_mm=point, gap_um=round(1000 * gap, 3)) for point, gap in gaps.items()])


def measure(path, plan=None, spans=False, same_deposits=None, check_bridges=False):
    text = listing(path)
    reference = layers(listing(same_deposits)) if same_deposits else None
    previous = None
    result = []
    offset = 0
    limits = {}
    settings = None
    if plan:
        settings = plan["settings"]
        limits = {i: (band, speed) for i, band, speed in plan["wall_limits"]}
        if len(limits) != plan["physical_checks"]["overhang_walls"] or len(limits) != len(plan["wall_limits"]):
            raise ValueError("Missing or repeated wall limits")
    for number, current in enumerate(layers(text), 1):
        if reference is not None:
            baseline = next(reference, None)
            if baseline is None:
                raise ValueError(f"Extra layer {number} compared with {same_deposits}")
            before, after = deposits(baseline), deposits(current)
            if before != after:
                raise ValueError(f"Layer {number} changed deposited geometry: "
                                 f"{(before - after).total()} removed, {(after - before).total()} added")
        result.append(analyze(number, current, previous, settings and settings["overhang_wall_mm_s"]))
        if previous is not None:
            if check_bridges:
                result[-1]["bridge_contacts"] = bridge_contacts(current, previous)
            if spans:
                result[-1]["free_spans_mm"] = free_spans(current, previous)
            free, unbridged, above = check_walls(number, current, previous, offset, limits, settings)
            result[-1]["sampled_free_mm"] = free
            result[-1]["sampled_free_above_10_mm"] = above
            if settings:
                result[-1]["unbridged_mm"] = unbridged
        previous = current
        offset += len(current)
    if reference is not None and next(reference, None) is not None:
        raise ValueError(f"Missing layer {len(result) + 1} compared with {same_deposits}")
    if limits:
        raise ValueError("Wall limits refer to missing or non-wall deposits")
    return result


def compare(actual, expected):
    for row, plan in zip(actual, expected, strict=True):
        for key in ("layer", "deposits", "groups", "unsupported_wall_moves"):
            if row[key] != plan[key]:
                raise ValueError(f"Layer {row['layer']} disagrees with plan on {key}")
        if (len(row["detached"]) != len(plan["detached"])
                or abs(row["reach_mm"] * 1000 - plan["reach_um"]) > 1.00001):
            raise ValueError(f"Layer {row['layer']} disagrees with planned support")
        # Two half-sample errors at the endpoints plus integer rounding.
        for role, length in row.get("free_spans_mm", {}).items():
            if abs(length * 1000 - plan[f"free_{role}_um"]) > 42:
                raise ValueError(f"Layer {row['layer']} disagrees on the longest free {role} span")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("listing", type=Path, help="Local or Studio G-code or sliced plate")
    parser.add_argument("--plan", type=Path, help="Local compare_x1c JSON for this exact input")
    parser.add_argument("--layers", action="store_true", help="Include per-layer measurements")
    parser.add_argument("--spans", action="store_true", help="Sample uninterrupted gaps along walls and lines")
    parser.add_argument("--bridge-contacts", action="store_true",
                        help="Report unsupported bridge move ends above the bed, including shared turns")
    parser.add_argument("--same-deposits", type=Path,
                        help="Require identical XY strokes per layer, role and width, preserving wall direction")
    args = parser.parse_args()
    ours = json.loads(args.plan.read_text())["ours"] if args.plan else None
    measured = measure(args.listing, ours, args.spans, args.same_deposits, args.bridge_contacts)
    if args.plan:
        [obj] = ours["support_checks"]
        compare(measured, obj["layers"])
    speeds = Counter()
    for row in measured:
        speeds.update(row["wall_mm_by_speed_without_contact"])
    summary = dict(file=str(args.listing), layers=len(measured),
                   unsupported_wall_mm=sum(speeds.values()),
                   sampled_free_mm=sum(row.get("sampled_free_mm", 0) for row in measured),
                   sampled_free_above_10_mm=sum(row.get("sampled_free_above_10_mm", 0) for row in measured),
                   max_unsupported_wall_mm_s=max(speeds, default=0),
                   deposits=sum(row["deposits"] for row in measured),
                   groups=sum(row["groups"] for row in measured),
                   max_reach_mm=max(row["reach_mm"] for row in measured),
                   detached_layers=[row["layer"] for row in measured if row["detached"]],
                   cantilever_layers=[row["layer"] for row in measured if row["reach_mm"] > 3.00000001])
    if ours:
        summary["unbridged_mm"] = sum(row.get("unbridged_mm", 0) for row in measured)
    if args.spans:
        summary["max_free_span_mm"] = {
            k: max(row.get("free_spans_mm", {}).get(k, 0) for row in measured)
            for k in ("wall", "line")
        }
    if args.same_deposits:
        summary["same_deposits_as"] = str(args.same_deposits)
    if args.bridge_contacts:
        checks = [row["bridge_contacts"] for row in measured[1:]]
        summary["bridge_contacts"] = dict(
            moves=sum(c["moves"] for c in checks),
            missed_moves=sum(c["missed_moves"] for c in checks),
            gaps=[dict(layer=i, **gap) for i, c in enumerate(checks, 2) for gap in c["gaps"]],
        )
    if args.layers:
        summary["measurements"] = measured
    print(json.dumps(summary))
    if summary["detached_layers"] or summary["cantilever_layers"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()

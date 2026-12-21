#!/usr/bin/env python3
# /// script
# requires-python = ">=3.10"
# dependencies = ["shapely>=2.1,<3"]
# ///
"""Audit X1C retractions, wipes and lift geometry in the local listing against compare_x1c JSON.

Reconstruct each transfer between deposits. Check the original crossing
against the Auto lift masks and the motion from the end of the wipe.
Check the signed filament budget and its position around the travel, or
prove an exception against internal regions, closed and emitted walls.
Rebuild short zero-flow links between final monotonic top rows separately.
"""
import argparse
import heapq
import json
import math
import zipfile
from pathlib import Path

import shapely as sh


def read(path):
    if path.suffix == ".gcode":
        return path.read_text()
    with zipfile.ZipFile(path) as archive:
        return archive.read("Metadata/plate_1.gcode").decode()


def check(ok, message):
    if not ok:
        raise ValueError(message)


def material_area(rings):
    # A Clipper path can touch itself or another path. Node and
    # polygonize all edges first, then select faces by winding just
    # as for the open-line intersection. Never drop an entire loop.
    loops = [r + [r[0]] for r in rings]
    lines = sh.node(sh.MultiLineString(loops))
    faces = sh.get_parts(sh.polygonize(sh.get_parts(lines)))
    edges = [(a, b) for r in loops for a, b in zip(r, r[1:]) if a[1] != b[1]]

    def filled(face):
        point = face.representative_point()
        x, y = point.x, point.y
        return sum(1 if by > ay else -1 for (ax, ay), (bx, by) in edges
                   if (ay > y) != (by > y) and ax + (bx - ax) * (y - ay) / (by - ay) > x) != 0

    return sh.union_all([face for face in faces if filled(face)])


def crosses_overhang(start, end, origin, areas):
    # The matched X1C has 200 µm layers. Test the original gap on the
    # departure layer and the two preceding layers, before retracing.
    fraction = min(1, 400 / math.tan(math.radians(3)) / math.dist(start[:2], end[:2]))
    a = [x - d for x, d in zip(start, origin)]
    b = [v + round((y - x) * fraction) for v, x, y in zip(a, start, end)]
    prefix = sh.LineString([a, b])
    layer = start[2] // 200
    return any(sh.intersection(prefix, areas[i], grid_size=1).length > 0
               for i in range(layer, layer - 3, -1) if i in areas)


def check_lift(moves, start, end, history, shape, label, origin, areas, forward=False):
    kind, n = shape
    check(0 <= n <= len(history) and len(moves) >= n + 3 and all(len(m) == 4 for m in moves[:n]),
          f"Truncated wipe at {label}")
    length = used = 0
    departure = start
    for i, (a, b, e, feed) in enumerate(moves[:n]):
        if forward:
            tip, previous = history[i]
            if i == 0:
                tip = start  # Actual departure after clipping the seam.
        else:
            previous, tip = history[-1 - i]
        size = math.dist(a, b)
        full = math.dist(a, previous)
        check(a == tip and a[2] == b[2] and size > 0 and full > 0, f"Off stroke at {label}")
        target = [x + (y - x) * min(1, (2000 - length) / full) for x, y in zip(a, previous)]
        check(math.dist(target, b) <= 0.71, f"Wrong wipe direction or length at {label}")
        length += size
        used -= round(e * 1000)
        check(e <= 0 and abs(e * 1000 - round(e * 1000)) < 1e-8 and abs(used - 760 * min(1, length / 2000)) <= 0.50001
              and -e * feed / 60 <= 30 * size / 1000 + 1e-8, f"Wipe E or speed at {label}")
        departure = b
    check(length <= 2001 and 0 <= used <= 760, f"Wipe exceeds budget at {label}")
    check(moves[n] == ((used - 800) / 1000, 1800) and moves[-1] == (0.8, 1800),
          f"Wrong stationary finish or prime at {label}")
    legs = moves[n + 1:-1]
    check(all(len(m) == 4 and m[2] == 0 for m in legs), f"E during lift at {label}")
    points = [m[1] for m in legs]
    z = start[2] + 400
    top = (*end[:2], z)
    if departure[:2] == end[:2] or z <= end[2] or start[2] > 249000:
        direct = [end]
        if departure[:2] != end[:2] and end[2] > start[2]:
            direct.insert(0, (*departure[:2], end[2]))
        check(kind == "Direct" and points == direct, f"Unexpected lift at {label}")
        return
    spiral = start[2] != end[2] or crosses_overhang(start, end, origin, areas)
    # A spiral may fall back to a vertical hop at the edge of the bed.
    check(kind in ("Spiral", "Normal") if spiral else kind == "Slope",
          f"Wrong Auto lift for original crossing at {label}")
    if kind == "Spiral":
        check(len(points) == 34 and points[31:] == [(*departure[:2], z), top, end],
              f"Open spiral at {label}")
        radius = 400 / (2 * math.pi * math.tan(math.radians(3)))
        center = [(x + y) / 2 for x, y in zip(departure[:2], points[15][:2])]
        step = 2 * math.pi / 32
        initial = math.atan2(departure[1] - center[1], departure[0] - center[0])
        for i, q in enumerate(points[:32], 1):
            angle = initial + step * i
            expected = (center[0] + radius * math.cos(angle), center[1] + radius * math.sin(angle))
            check(math.dist(q[:2], expected) < 1.6 and abs(q[2] - start[2] - i * 400 / 32) <= 0.5,
                  f"Distorted spiral at {label}")
    elif kind == "Slope":
        check(start[2] == end[2] and len(points) in (2, 3) and points[-2:] == [top, end],
              f"Wrong sloped lift at {label}")
        distance = math.dist(departure[:2], end[:2])
        fraction = min(1, 400 / math.tan(math.radians(3)) / distance)
        expected = [x + fraction * (y - x) for x, y in zip(departure[:2], end[:2])]
        check(points[0][2] == z and math.dist(points[0][:2], expected) <= 0.71,
              f"Wrong slope or clearance at {label}")
    else:
        check(kind == "Normal" and points == [(*departure[:2], z), top, end],
              f"Wrong normal lift at {label}")


def check_clearance(links, walls):
    # Some walls may be printed after the link. Include all listed walls,
    # even those whose overhang classifications change within the loop.
    if links and walls:
        printed = sh.MultiLineString(walls)
        for link, label in links:
            check(link.disjoint(printed), f"Crossed a printed wall at {label}")


def check_internal(link, mask, boundaries, minimum, radius, label):
    check(mask.contains(link) and link.disjoint(boundaries), f"Outside or crossing at {label}")
    if link.length <= minimum or not minimum or not radius:
        return
    # Use GEOS interpolation and nearest distance on all the original
    # centerlines, including sections trimmed off for seam gaps.
    offset = 0
    run = 0
    while offset <= link.length:
        distance = boundaries.distance(link.interpolate(offset))
        run = run + 1 if distance <= radius else 0
        # Three successive samples span one full minimum travel distance.
        check(run < 3, f"Sustained wall proximity at {label}")
        offset += max(minimum / 2, distance - radius)


def covered_top_link(previous, row, width):
    a, b = previous
    c, d = row
    if not 0 < math.dist(b, c) <= 3 * width:
        return False
    # Independently test containment in the round-ended footprints of
    # the two printed strokes. Preserve the actual motion as the link.
    beads = sh.buffer(sh.MultiLineString([[a[:2], b[:2]], [c[:2], d[:2]]]), width / 2, quad_segs=32)
    return beads.covers(sh.LineString([b[:2], c[:2]]))


def verify(text, ours):
    plan = ours["retraction_checks"]
    settings = ours["settings"]
    direction = settings.get("loop_direction", "Source")
    check(direction in ("Source", "CounterClockwise", "Clockwise"), "Unknown loop direction")
    check((plan["minimum_um"], plan["distance_um"], plan["speed_mm_s"]) == (1000, 800, 30),
          "Unexpected X1C retraction settings")
    check(settings["retract_when_changing_layer"], "Layer retractions disabled")
    check(plan["line_width_um"] == 420, "Unexpected Auto lift line width")
    areas = {int(i): material_area(rings) for i, rings in plan["hop_areas_um"].items()}
    check(1 not in areas, "Unexpected first-layer overhang")
    skips = {i: (layer, points) for i, layer, points in plan["skipped"]}
    check(len(skips) == len(plan["skipped"]), "Duplicate skip")
    check(not skips or (settings["reduce_infill_retraction"] and settings["sparse_percent"] > 0),
          "Unexpected reduction")
    check(plan["wall_proximity_um"] == 450, "Unexpected X1C wall proximity")
    check(len(skips) == plan["eligible"], "Unused or duplicate eligible links")
    check((plan["hop_strategy"], plan["hop_um"], plan["above_um"], plan["below_um"],
           plan["wipe_um"], plan["before_percent"]) == ("Auto", 400, 0, 249000, 2000, 0),
          "Unexpected X1C transfer settings")
    lifts = {i: (kind, n) for i, kind, n in plan["lifts"]}
    check(len(lifts) == len(plan["lifts"]), "Duplicate lift")
    # Ranges identify entities even if adjacent paths touch. Check their
    # printed roles and infer the stroke and start cap from the listing.
    loops = {}
    last_end = 0
    wall_ranges = ((a, b, False) for a, b in plan.get("wall_loops", []))
    variable_ranges = ((a, b, True) for a, b in plan.get("variable_loops", []))
    for first, end, variable in heapq.merge(wall_ranges, variable_ranges):
        check(last_end <= first < end <= ours["deposition"]["segments"], "Invalid loop range")
        last_end = end
        loops[end] = first, variable
    # Pass membership comes from the final row order. Derive link eligibility
    # from the listing, independently of the reported indices and retractions.
    top_pass = {}
    last_end = 0
    for first, end in plan.get("top_passes", []):
        check(last_end <= first < end <= ours["deposition"]["segments"], "Invalid top pass")
        last_end = end
        top_pass.update((i, first) for i in range(first, end))
    counts = dict(wipes=0, loop_wipes=0, linked_wipes=0, slopes=0, spirals=0, normal=0)
    if "top_links" in plan:
        indices = plan["top_links"]
        check(isinstance(indices, list) and all(type(i) is int and 0 < i < ours["deposition"]["segments"]
                                                for i in indices), "Invalid top link index")
        top_links = set(indices)
        check(len(top_links) == len(indices), "Duplicate top link")
        check(top_links.isdisjoint(skips) and top_links.isdisjoint(lifts), "Conflicting top link")
        counts["top_links"] = len(top_links)
    top_history = []
    history = []
    widths = []
    roles = []
    width = last_width = None
    masks = {}
    for number, rings in plan["internal_um"].items():
        lines = rings + plan["walls_um"][number]
        boundaries = sh.MultiLineString([r + [r[0]] for r in lines])
        masks[int(number)] = material_area(rings), boundaries
    fill_roles = {"Gap infill", "Sparse infill", "Internal solid infill", "Floating vertical shell",
                  "Vertical shell", "Bridge", "Internal bridge", "Top surface", "Bottom surface"}
    origin = plan["origin_um"]
    count = layer = pairs = saved = changes = 0
    longest = 0
    last = role = None
    here = (None, None, None)
    absolute = relative_e = False
    transfer = []
    walls = []
    links = []
    for line_number, line in enumerate(text.splitlines(), 1):
        if line == "; CHANGE_LAYER":
            check_clearance(links, walls)
            layer += 1
            walls.clear()
            links.clear()
        if line.startswith("; LINE_WIDTH: "):
            width = round(float(line.removeprefix("; LINE_WIDTH: ")) * 1000)
        if line.startswith("; FEATURE: "):
            role = line.removeprefix("; FEATURE: ").strip()
            if role == "Custom" and layer:
                break
        parts = line.partition(";")[0].split()
        if not parts:
            continue
        op = parts[0]
        if op in ("G90", "G91"):
            absolute = op == "G90"
        if op in ("M82", "M83"):
            relative_e = op == "M83"
        label = f"layer {layer}, line {line_number}"
        if op not in ("G0", "G1"):
            check(not layer or op not in ("G2", "G3", "G10", "G11", "G20", "G91", "M82", "G92"),
                  f"Unsupported model command at {label}")
            continue
        words = {w[0]: float(w[1:]) for w in parts[1:] if w[0] in "XYZEF" and len(w) > 1}
        if not layer:
            if absolute:
                here = tuple(round(words[k] * 1000) if k in words else here[j]
                             for j, k in enumerate("XYZ"))
            else:
                here = (None, None, None)
            continue
        check(absolute and relative_e and None not in here, f"Missing motion state at {label}")
        e = words.get("E", 0)
        if not words.keys() & set("XYZ"):
            if e:
                transfer.append((e, words.get("F")))
            continue
        check(words.keys() >= set("XYZ"), f"Incomplete XYZ at {label}")
        to = tuple(round(words[k] * 1000) for k in "XYZ")
        if e <= 0:
            speed = words.get("F", 0) / 60
            check(all(abs(words[k] * 1000 - v) < 1e-8 for k, v in zip("XYZ", to)),
                  f"Off-grid transfer at {label}")
            length = math.dist(here, to)
            check(length > 0 and 0 < speed <= 500.00001
                  and speed * abs(to[2] - here[2]) <= 20.00001 * length, f"XYZ speed at {label}")
            transfer.append((here, to, e, words["F"]))
            here = to
            continue
        check(e > 0 and to[2] == here[2] == layer * 200 and here != to, f"Bad deposit at {label}")
        if last:
            start, number, before = last
            step = layer != number
            distance = math.dist(start[:2], here[:2])
            changes += int(step)
            # A zero-flow leg within a multipath is not an infill exception.
            # Older reports lack this policy and retain ordinary gap rules.
            top_link = False
            if "top_links" in plan:
                top_link = (count in top_pass and top_pass[count] < count and not step
                            and before == role == "Top surface" and width is not None
                            and width == last_width and 0 < distance <= 3 * width)
                check(top_link == (count in top_links), f"Wrong top link at {label}")
            required = (step or distance >= plan["minimum_um"]) and count not in skips and not top_link
            if count in skips:
                n, expected = skips.pop(count)
                segment = [[p[0] - origin[0], p[1] - origin[1]] for p in (start, here)]
                check(not step and layer == n and expected == segment and before in fill_roles
                      and role in fill_roles and distance >= plan["minimum_um"], f"Wrong skip at {label}")
                check_internal(sh.LineString(segment), *masks[layer], plan["minimum_um"],
                               plan["wall_proximity_um"], label)
                links.append((sh.LineString([start[:2], here[:2]]), label))
                saved += 1
                longest = max(longest, distance)
            if required:
                pairs += 1
                shape = lifts.pop(count, ("Direct", 0))
                forward = False
                stroke = history
                if top_history:
                    check(count not in loops, f"Top pass overlaps loop at {label}")
                    stroke = top_history
                    counts["linked_wipes"] += int(shape[1] > 1)
                if count in loops:
                    n = count - loops[count][0]
                    stroke = history[-n:]
                    head, second = stroke[0]
                    forward = (n == len(history) and head[2] == start[2] and start != second
                               and math.dist(head, start) * 2 < widths[-n])
                check_lift(transfer, start, here, stroke, shape, label, origin, areas, forward)
                counts["loop_wipes"] += int(forward and shape[1] > 0)
                counts["wipes"] += int(shape[1] > 0)
                if shape[0] != "Direct":
                    counts[dict(Spiral="spirals", Slope="slopes", Normal="normal")[shape[0]]] += 1
            else:
                check([m[:3] for m in transfer] == ([(start, here, 0)] if distance else []),
                      f"Unexpected travel or E pair at {label}")
                # Cooling can lower the feed. A first-layer override can
                # replace the regular skin speed, so keep the XYZ cap there.
                if top_link and layer > 1:
                    check(transfer[0][3] <= 60 * settings["skin_mm_s"],
                          f"Top link exceeds skin speed at {label}")
            # Overhang classification can split the printed label inside
            # one uninterrupted perimeter. Check continuity by coordinates.
            if transfer or step:
                history.clear()
                widths.clear()
                roles.clear()
        else:
            check(not transfer, "Unexpected move before first deposit")
        if count in top_pass:
            check(role == "Top surface" and width, f"Invalid top row at {label}")
            if count == top_pass[count]:
                top_history.clear()
            else:
                check(last and not step and before == role, f"Broken top pass at {label}")
                # The two printed strokes must cover the entire link.
                # A retraction or an intervening stroke ends the history.
                if (width == last_width and (top_link or distance < plan["minimum_um"])
                        and [m[:3] for m in transfer] == [(start, here, 0)]
                        and covered_top_link(top_history[-1], (here, to), width)):
                    top_history.append((start, here))
                else:
                    top_history.clear()
            top_history.append((here, to))
        else:
            top_history.clear()
        last_width = width
        if role and role.endswith("wall"):
            walls.append([here[:2], to[:2]])
        widths.append(width)
        roles.append(role)
        history.append((here, to))
        last = to, layer, role
        here = to
        count += 1
        if count in loops:
            first, variable = loops[count]
            n = count - first
            check(0 < n <= len(history) and all(widths[-n:]), f"Broken loop at {label}")
            head = history[-n][0]
            # Seam clipping can round by half a micron per axis and
            # drop the residual edge if it is one grid step or less.
            cut = settings["seam_gap_um"] + math.hypot(1.5, 1.5)
            if variable:
                check(role in ("Gap infill", "Outer wall") and all(r == role for r in roles[-n:])
                      and head[2] == to[2] and math.dist(head, to) <= cut,
                      f"Invalid variable-width loop at {label}")
            else:
                check(all(r and r.endswith("wall") for r in roles[-n:]), f"Broken wall at {label}")
            if direction != "Source":
                # Close the printed stroke by a chord. The omitted seam
                # can change twice the signed area by at most cut².
                x, y = head[:2]
                area = sum((a[0] - x) * (b[1] - y) - (a[1] - y) * (b[0] - x)
                           for a, b in history[-n:])
                if abs(area) > cut * cut:
                    check((area > 0) == (direction == "CounterClockwise"), f"Wrong winding at {label}")
        transfer.clear()
    else:
        raise ValueError("Missing end of model")
    check_clearance(links, walls)
    check(not skips and not lifts and not transfer and changes + 1 == layer, "Incomplete model")
    check(pairs == ours["retractions"] and count == ours["deposition"]["segments"], "Plan count mismatch")
    if "loop_wipes" in ours.get("travel_checks", {}):
        check(counts["loop_wipes"] == ours["travel_checks"]["loop_wipes"], "Wrong forward loop wipe count")
    return dict(pairs=pairs, skipped=saved, longest_mm=longest / 1000, changes=changes, deposits=count, **counts)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("listing", type=Path)
    parser.add_argument("--plan", required=True, type=Path)
    args = parser.parse_args()
    print(json.dumps(verify(read(args.listing), json.loads(args.plan.read_text())["ours"])))

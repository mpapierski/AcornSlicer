#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Compares the lines that the printer's own G-code templates give with Bambu Studio's.

compare-studio-templates.py DIR

DIR holds what `studio_parity CORPUS --write DIR` saved: NAME.ours and NAME.studio. Everything up to
the end of the machine's start G-code is compared, then every filament start, layer change, time-lapse
and end block, in their order and with the empty lines after them. Between them stand lines that
other stages write. Left out are progress lines of the time estimator and the tag at the end of the
start G-code. Fails if a line differs.
"""
import collections, pathlib, re, sys

# Hook, its first line, its last line with text. The end goes on to the end of the listing.
HOOKS = (
    ("filament start", "; filament start gcode", "M142 P1 R35 S40"),
    ("layer change", "; layer num/total_layer_count: ", "M991 S0 P"),
    ("time lapse", ";========Date 20250206========", "; SKIPPABLE_END"),
    ("end", "; filament end gcode", None),
)
PROGRESS = re.compile(r"M73 P\d+ R\d+")
START_END = "; MACHINE_START_GCODE_END"


def blocks(path):
    """Hook and lines of every block."""
    lines = [line for line in path.read_text().split("\n") if not PROGRESS.fullmatch(line)]
    first = lines.index(HOOKS[0][1])
    yield "start", [line for line in lines[:first] if line != START_END]
    at = first
    while at < len(lines):
        hook = next((hook for hook in HOOKS if lines[at].startswith(hook[1])), None)
        if hook is None:
            at += 1
            continue
        name, _, last = hook
        end = at
        while end < len(lines) and (last is None or not lines[end].startswith(last)):
            end += 1
        end += 1
        while end < len(lines) and not lines[end]:
            end += 1
        yield name, lines[at:end]
        at = end


def differences(case):
    ours, theirs = (list(blocks(case.with_suffix(side))) for side in (".ours", ".studio"))
    names = [[name for name, _ in side] for side in (ours, theirs)]
    if names[0] != names[1]:
        counts = [dict(collections.Counter(side)) for side in names]
        yield "order", f"blocks {counts[0]}", f"{counts[1]}"
    for (name, a), (_, b) in zip(ours, theirs):
        for x, y in zip(a + [None] * (len(b) - len(a)), b + [None] * (len(a) - len(b))):
            if x != y:
                yield name, x, y


def main():
    cases = sorted(pathlib.Path(sys.argv[1]).glob("*.studio"))
    compared, total, wrong = 0, 0, 0
    for case in cases:
        found = list(differences(case))
        compared += sum(len(lines) for _, lines in blocks(case))
        total += len(found)
        wrong += bool(found)
        # A value that every layer repeats is shown once.
        for hook in dict.fromkeys(name for name, _, _ in found):
            same = [(ours, theirs) for name, ours, theirs in found if name == hook]
            print(f"{case.stem} · {hook} · {len(same)} lines · {same[0][0]!r} for {same[0][1]!r}")
    print(f"{total} of {compared} template lines differ, in {wrong} of {len(cases)} cases")
    return int(not cases or total > 0)


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""First record per step in which two dumps differ: first-difference.py A.jsonl B.jsonl"""
import json, sys


def where(a, b, path=""):
    if type(a) is not type(b):
        return path, a, b
    if isinstance(a, dict):
        for k in a:
            if a[k] != b.get(k):
                return where(a[k], b.get(k), f"{path}.{k}")
    elif isinstance(a, list):
        if len(a) != len(b):
            return f"{path}.length", len(a), len(b)
        for i, (x, y) in enumerate(zip(a, b)):
            if x != y:
                return where(x, y, f"{path}[{i}]")
    return path, a, b


def main():
    seen = {}
    with open(sys.argv[1]) as fa, open(sys.argv[2]) as fb:
        for la, lb in zip(fa, fb):
            step = la[9 : la.index('"', 9)]
            count = seen.setdefault(step, [0, 0, None])
            count[0] += 1
            if la != lb:
                count[1] += 1
                if count[2] is None:
                    a, b = json.loads(la), json.loads(lb)
                    path, x, y = where(a, b)
                    count[2] = f"layer {a['layer']} region {a['region']} {a['type']} {path}: {str(x)[:120]} != {str(y)[:120]}"
        if fa.readline() or fb.readline():
            print("one dump is longer")
    for step, (total, bad, first) in seen.items():
        print(f"{step:28} {bad:6} of {total:6} differ  {first or ''}")


if __name__ == "__main__":
    main()

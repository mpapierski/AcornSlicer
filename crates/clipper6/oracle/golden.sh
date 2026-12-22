#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-only
# Writes tests/golden.txt from the results of the harness that run.sh leaves in the work
# directory. Usage: golden.sh <work directory> <mesh.stl>
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
target=$(cargo metadata --no-deps --format-version 1 | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')
oracle=$target/release/examples/oracle
mesh=$2
cd "$1"
{
    echo "# Cases of oracle/gen.rs and the results of Bambu Studio's own code, v02.09.02.62,"
    echo "# compiled by oracle/build.sh with $(clang++ --version | head -1)."
    echo "# One line of words is a case, see oracle/harness.cpp, the next one is its result."
    for family in $("$oracle" families); do
        "$oracle" gen "$family" 1 3000 > golden.in
        ./harness < golden.in > golden.out
        echo "# $family, seed 1"
        "$oracle" golden golden.in golden.out 15 260
    done
    "$oracle" contours "$mesh" > golden.in
    ./harness < golden.in > golden.out
    echo "# layer_chain, $(basename "$mesh")"
    "$oracle" golden golden.in golden.out 2 1000000
} > "$here/../tests/golden.txt"
rm golden.in golden.out

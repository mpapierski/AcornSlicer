#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-only
# Compares this crate with Bambu Studio's own code on random cases of every family and on
# the layers of meshes. Prints one line for each comparison and fails if any result differs.
# Usage: run.sh <Studio checkout> <work directory> <seed> <cases per family> [mesh.stl...]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
"$here/build.sh" "$1" "$2"
cargo build --release -p clipper6 --example oracle
target=$(cargo metadata --no-deps --format-version 1 | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')
export ORACLE=$target/release/examples/oracle
cd "$2"
seed=$3 count=$4
shift 4

compare() {
    local name=$1 status=0
    shift
    "$ORACLE" "$@" > "$name.in"
    ./harness < "$name.in" > "$name.out" 2> "$name.err"
    local result
    result=$("$ORACLE" cmp "$name.in" "$name.out") || status=1
    echo "$name: $result"
    rm "$name.in" "$name.out"
    return $status
}
export -f compare

status=0
"$ORACLE" families |
    xargs -P "${JOBS:-4}" -I '{}' bash -c "compare {}.$seed gen {} $seed $count" || status=1
for mesh; do
    compare "mesh.$(basename "$mesh")" contours "$mesh" || status=1
done
exit $status

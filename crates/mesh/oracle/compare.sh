#!/bin/sh
# Compares the port with Studio on every STL given on the command line or, one
# per line, on standard input.
#   ORACLE=<build.sh output>/oracle DUMP=<target>/release/examples/oracle_dump \
#       compare.sh <scratch directory> [part.stl ...]
OUT="$1"
shift
mkdir -p "$OUT"
total=0
failed=0
check() {
    total=$((total + 1))
    "$DUMP" planes "$1" "$OUT/planes" && printf '%s: ' "$1" &&
        "$ORACLE" "$1" "$OUT/planes" "$OUT/studio" && "$DUMP" "$1" "$OUT/planes" "$OUT/port" &&
        cmp "$OUT/studio" "$OUT/port" || {
        echo "DIFFERENT: $1"
        failed=$((failed + 1))
    }
}
if [ $# -gt 0 ]; then
    for part in "$@"; do check "$part"; done
else
    while IFS= read -r part; do check "$part"; done
fi
echo "$total compared, $failed different"
[ "$failed" -eq 0 ]

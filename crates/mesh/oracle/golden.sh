#!/bin/sh
# Rewrites tests/golden from the oracle and the SDK's std::sort.
#   ORACLE=<build.sh output>/oracle DUMP=<target>/release/examples/oracle_dump \
#       SDK=<sdk> golden.sh <scratch directory>
set -e
OUT="$1"
HERE="$(cd "$(dirname "$0")" && pwd)"
GOLDEN="$HERE/../tests/golden"
SDK="${SDK:-$(xcrun --show-sdk-path)}"
rm -rf "$OUT/cases"
mkdir -p "$OUT/cases" "$GOLDEN"
"$DUMP" cases 100 "$OUT/cases"
{
    echo "# FNV-1a of what Bambu Studio v02.09.02.62 makes of tests/cases. See oracle/golden.sh."
    find "$OUT/cases" -name '*.stl' | sort | while IFS= read -r part; do
        "$DUMP" planes "$part" "$OUT/planes"
        "$ORACLE" "$part" "$OUT/planes" "$OUT/studio" > /dev/null
        "$DUMP" digest "$OUT/studio" "$(basename "$part" .stl)"
    done
} > "$GOLDEN/import.txt"
clang++ -std=c++17 -O2 -arch arm64 -isysroot "$SDK" "$HERE/sort.cpp" -o "$OUT/sort"
{
    echo "# FNV-1a of the order that std::sort of the macOS SDK 26.5 gives. See oracle/sort.cpp."
    "$OUT/sort"
} > "$GOLDEN/sort.txt"

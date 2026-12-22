#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-only
# Compiles the harness against an unmodified checkout of Bambu Studio v02.09.02.62.
# Usage: build.sh <checkout> <output directory>
# Needs clang++, the Boost headers and src/{clipper,libslic3r,eigen} of the checkout. The
# macOS SDK decides on libc++, whose std::sort orders ties: the shipped application was
# built with SDK 26.5.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
src=$1/src
out=$2
boost=${BOOST_INCLUDE:-/opt/homebrew/include}
sdk=${SDKROOT:-/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk}
mkdir -p "$out"
flags=(-O2 -std=c++17 -DNDEBUG -isysroot "$sdk" -mmacosx-version-min=11.0 -arch arm64 -w
    -I"$here/stubs" -I"$src" -I"$src/libslic3r" -I"$src/eigen" -isystem "$boost")

# ShortestPath.cpp drags in the whole of libslic3r; take its chaining functions only.
{
    echo '#include "clipper.hpp"'
    echo '#include "ShortestPath.hpp"'
    echo '#include "KDTreeIndirect.hpp"'
    echo '#include "MutablePriorityQueue.hpp"'
    echo '#include <cmath>'
    echo 'namespace Slic3r {'
    sed -n -e 18,395p -e 974,987p -e 1073,1082p -e 1964,1978p "$src/libslic3r/ShortestPath.cpp"
    cat <<'END'
}
using namespace Slic3r;
std::vector<std::pair<size_t, bool>> oracle_chain_segments(
    const Points &ends, const std::vector<int> &could_reverse, const Point *start_near)
{
    auto end_point = [&ends](size_t idx, bool first) -> const Point& { return ends[2 * idx + (first ? 0 : 1)]; };
    auto reverse   = [&could_reverse](size_t idx) { return could_reverse[idx] != 0; };
    return chain_segments_greedy_constrained_reversals<Point, decltype(end_point), decltype(reverse)>(end_point, reverse, ends.size() / 2, start_near);
}
END
} > "$out/chain.cpp"

objects=()
compile() {
    objects+=("$out/$2.o")
    if [ ! -e "$out/$2.o" ] || [ "$1" -nt "$out/$2.o" ]; then
        clang++ "${flags[@]}" -c "$1" -o "$out/$2.o"
    fi
}
for f in Point Line MultiPoint Polygon Polyline ExPolygon BoundingBox ClipperUtils clipper; do
    compile "$src/libslic3r/$f.cpp" "$f"
done
compile "$src/clipper/clipper_z.cpp" clipper_z
compile "$out/chain.cpp" chain
compile "$here/harness.cpp" harness
# Members that are never called refer to the rest of libslic3r.
clang++ "${flags[@]}" -Wl,-dead_strip -Wl,-undefined,dynamic_lookup "${objects[@]}" -o "$out/harness"

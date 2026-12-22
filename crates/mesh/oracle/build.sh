#!/bin/sh
# Builds the oracle from unmodified Studio v02.09.02.62 sources.
#   STUDIO=<checkout> DEPS=<headers> [SDK=<sdk>] build.sh <output directory>
# The installed app was built with SDK 26.5. Use the same libc++.
set -e
. "$(dirname "$0")/flags.sh"
OUT="$1"
mkdir -p "$OUT"
units="$HERE/main.cpp $HERE/import.cpp $HERE/slicer.cpp $HERE/runtime.cpp"
for f in connect normals shared stlinit stl_io util; do units="$units $STUDIO/src/admesh/$f.cpp"; done
for f in MeshDiagnostics MeshRaycast BoundingBox Point MultiPoint Line Polyline Polygon ExPolygon clipper ClipperUtils LocalesUtils; do units="$units $STUDIO/src/libslic3r/$f.cpp"; done
objects=""
for unit in $units; do
    object="$OUT/$(basename "$unit" .cpp).o"
    if [ ! -e "$object" ] || [ "$unit" -nt "$object" ]; then
        clang++ $CXXFLAGS -c "$unit" -o "$object"
    fi
    objects="$objects $object"
done
# Studio units that no reached function calls stay unresolved.
clang++ -arch arm64 -isysroot "$SDK" $objects -Wl,-undefined,dynamic_lookup -Wl,-dead_strip -L"$DEPS/lib" -ltbb -o "$OUT/oracle"

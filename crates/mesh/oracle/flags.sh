# Shared by build.sh. STUDIO is a v02.09.02.62 checkout, DEPS holds the
# pinned cereal and qhull headers plus boost, tbb and oneapi headers in inc/
# and libtbb in lib/.
: "${STUDIO:?path to the BambuStudio v02.09.02.62 checkout}"
: "${DEPS:?directory with cereal-1.3.0, qhull-8.0.1 and inc}"
SDK="${SDK:-$(xcrun --show-sdk-path)}"
HERE="$(cd "$(dirname "$0")" && pwd)"
CXXFLAGS="-std=c++17 -O2 -DNDEBUG -arch arm64 -mmacosx-version-min=11.0 -isysroot $SDK -w -include sstream
 -I$HERE/stub -I$HERE -I$STUDIO/src -I$STUDIO/src/libslic3r -I$STUDIO/src/clipper
 -isystem $STUDIO/src/eigen -isystem $STUDIO/src/libigl
 -I$DEPS/cereal/cereal-1.3.0/include -I$DEPS/qhull/qhull-8.0.1/src -I$DEPS/inc"

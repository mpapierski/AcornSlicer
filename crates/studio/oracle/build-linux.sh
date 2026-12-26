#!/bin/bash
# Build studio-defined for x86-64 Linux from nothing but this directory:
#
#   build-linux.sh DIR
#
# leaves DIR/studio-defined and Studio's presets, DIR/profiles/BBL.json and BBL/, both from the pinned
# commit. DIR/work holds sources and objects, 3 GB, and can go afterwards. Needs docker, git, curl
# and shasum. JOBS limits the compilers, and DOCKER_FLAGS has more options for `docker run`.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
[ $# = 1 ] || { sed -n '2,8s/^# \{0,1\}//p' "$0"; exit 2; }
mkdir -p "$1/work/oracle"
out="$(cd "$1" && pwd)"
work="$out/work"; repo="$work/studio-src/repo"
export JOBS="${JOBS:-$(nproc)}"

"$here/fetch-source.sh" "$repo" /version.inc /src/ /deps/CGAL/ /resources/profiles/BBL/ /resources/profiles/BBL.json
cd "$work/oracle"
cp -R "$here"/. .
./fetch-deps.sh
docker build -q -t studio-oracle - < Dockerfile
run() {
    # shellcheck disable=SC2086 # several options
    docker run --rm ${DOCKER_FLAGS:-} -u "$(id -u):$(id -g)" -e HOME=/tmp -e JOBS -v "$work:$work" -w "$PWD" studio-oracle "$@"
}
run ./build-deps.sh
run rsync -a --delete "$repo/src/" src/
# Copies of the files that differ, as in README.md.
apply() { # patch from to
    rm -rf "$3"
    grep '^+++ ' "patches/$1.patch" | sed 's|.*/src/libslic3r/||' | while read -r f; do
        mkdir -p "$3/$(dirname "$f")" && cp "$2/$f" "$3/$f"
    done
    run patch -s -d "$3" -p3 -i "../patches/$1.patch"
}
apply oracle src/libslic3r patched
apply defined patched defined
run python3 gen-sources.py "$repo/src/libslic3r/CMakeLists.txt" > sources.txt
run cmake -S . -B build -G Ninja
run ninja -C build -j "$JOBS" studio-defined
run strip -o "$work/studio-defined" build/studio-defined

mkdir -p "$out/profiles"
cp -R "$repo/resources/profiles/." "$out/profiles/"
mv "$work/studio-defined" "$out/studio-defined"
echo "$out/studio-defined"

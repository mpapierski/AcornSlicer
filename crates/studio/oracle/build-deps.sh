#!/bin/bash
# Build the pinned dependencies as static libraries into deps/install.
# Same versions and options as Studio's deps/*/*.cmake.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
repo="$root/../studio-src/repo"
src="$root/deps/src"; bld="$root/deps/build"; pfx="$root/deps/install"
jobs="${JOBS:-4}"
mkdir -p "$src" "$bld" "$pfx"
common=(-G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$pfx"
    -DCMAKE_PREFIX_PATH="$pfx" -DCMAKE_POLICY_VERSION_MINIMUM=3.5
    -DBUILD_SHARED_LIBS=OFF -DCMAKE_POSITION_INDEPENDENT_CODE=ON
    -DCMAKE_C_COMPILER=/usr/bin/clang -DCMAKE_CXX_COMPILER=/usr/bin/clang++ -Wno-dev)
if [ "$(uname)" = Darwin ]; then
    sdk=/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk
    common+=(-DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=11.0 -DCMAKE_OSX_SYSROOT="$sdk")
    context=(-DBOOST_CONTEXT_ABI=aapcs -DBOOST_CONTEXT_ARCHITECTURE=arm64)
else
    common+=(-DCMAKE_C_FLAGS=-mfma -DCMAKE_CXX_FLAGS="-stdlib=libc++ -mfma")
    context=()
fi
unpack() { # archive dir
    [ -d "$src/$2" ] && return
    rm -rf "$src/$2.tmp"; mkdir -p "$src/$2.tmp"
    case "$1" in
        *.zip) unzip -q "$root/dl/$1" -d "$src/$2.tmp" ;;
        *) tar xf "$root/dl/$1" -C "$src/$2.tmp" ;;
    esac
    mv "$src/$2.tmp"/* "$src/$2"; rmdir "$src/$2.tmp"
}
stage() { # name args...
    local name="$1"; shift
    [ -f "$bld/$name.done" ] && return
    cmake -S "$src/$name" -B "$bld/$name" "${common[@]}" "$@"
    cmake --build "$bld/$name" -j "$jobs"
    cmake --install "$bld/$name" >/dev/null
    rm -rf "$bld/$name"; touch "$bld/$name.done"
}
unpack tbb.zip tbb
stage tbb -DTBB_BUILD_SHARED=OFF -DTBB_TEST=OFF -DTBB_STRICT=OFF
unpack nlopt.tar.gz nlopt
stage nlopt -DNLOPT_PYTHON=OFF -DNLOPT_OCTAVE=OFF -DNLOPT_MATLAB=OFF -DNLOPT_GUILE=OFF -DNLOPT_SWIG=OFF -DNLOPT_TESTS=OFF
unpack libnoise.zip libnoise
stage libnoise
unpack cereal.zip cereal
stage cereal -DJUST_INSTALL_CEREAL=ON -DSKIP_PERFORMANCE_COMPARISON=ON -DBUILD_TESTS=OFF
unpack boost.tar.gz boost
stage boost '-DBOOST_INCLUDE_LIBRARIES=system;filesystem;thread;log;locale;regex;chrono;atomic;date_time;iostreams;nowide;geometry;polygon;multi_array;property_tree;foreach;format;bind;container;uuid;beast;asio;dll;process;multiprecision;graph;property_map;heap;functional;assign;bimap;circular_buffer;dynamic_bitset;any;variant;optional;math;random;rational;spirit;phoenix;interprocess;endian;crc;program_options;serialization;stacktrace;signals2;unordered;pool;ptr_container;tti;hana;parameter;coroutine;gil;icl;iterator;range;tokenizer;units;scope_exit;local_function;convert;lexical_cast;numeric/interval;numeric/ublas;compute' \
    -DBOOST_LOCALE_ENABLE_ICU=OFF -DBOOST_IOSTREAMS_ENABLE_ZSTD=OFF -DBOOST_IOSTREAMS_ENABLE_LZMA=OFF -DBUILD_TESTING=OFF "${context[@]}"
# CGAL is header only; collect the per-package include trees.
if [ ! -f "$bld/cgal.done" ]; then
    rm -rf "$src/cgal"; unpack cgal.zip cgal
    (cd "$src/cgal" && patch -p1 -s --ignore-whitespace < "$repo/deps/CGAL/0001-clang19.patch")
    mkdir -p "$pfx/include"
    for d in "$src"/cgal/*/include/CGAL; do rsync -a "$d" "$pfx/include/"; done
    touch "$bld/cgal.done"
fi
echo deps done

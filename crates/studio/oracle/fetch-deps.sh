#!/bin/bash
# Download the dependency versions named in Studio's deps/*/*.cmake and check
# the SHA-256 digests recorded there.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$root/dl" "$root/deps"
get() { # name url sha256
    local out="$root/dl/$1"
    if [ ! -f "$out" ]; then
        curl -fsSL --retry 3 -o "$out.part" "$2"
        mv "$out.part" "$out"
    fi
    echo "$3  $out" | shasum -a 256 -c - || { rm "$out"; exit 1; }
}
get boost.tar.gz https://github.com/boostorg/boost/releases/download/boost-1.84.0/boost-1.84.0.tar.gz 4d27e9efed0f6f152dc28db6430b9d3dfb40c0345da7342eaa5a987dde57bd95
get cgal.zip https://github.com/CGAL/cgal/archive/refs/tags/v5.4.zip d7605e0a5a5ca17da7547592f6f6e4a59430a0bc861948974254d0de43eab4c0
get cereal.zip https://github.com/USCiLab/cereal/archive/refs/tags/v1.3.0.zip 71642cb54658e98c8f07a0f0d08bf9766f1c3771496936f6014169d3726d9657
get nlopt.tar.gz https://github.com/stevengj/nlopt/archive/v2.5.0.tar.gz c6dd7a5701fff8ad5ebb45a3dc8e757e61d52658de3918e38bab233e7fd3b4ae
get tbb.zip https://github.com/oneapi-src/oneTBB/archive/refs/tags/v2021.5.0.zip 83ea786c964a384dd72534f9854b419716f412f9d43c0be88d41874763e7bb47
get libnoise.zip https://github.com/bambulab/libnoise/archive/refs/tags/v1.0.0.zip 7aae3433e4c841a1b15ddf40dc995b3d32efb154b92b6796888002e275bff859
get qhull.zip https://github.com/qhull/qhull/archive/v8.0.1.zip 5287f5edd6a0372588f5d6640799086a4033d89d19711023ef8229dd9301d69b

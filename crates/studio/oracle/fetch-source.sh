#!/bin/bash
# Check out some paths of Bambu Studio's repository at the pinned commit:
#
#   fetch-source.sh DIR PATH...
set -euo pipefail
[ $# -ge 2 ] || { sed -n '2,4s/^# \{0,1\}//p' "$0"; exit 2; }
commit=23a33758933e712c6041e1f8f135f7d6b50004aa # v02.09.02.62
mkdir -p "$1" && cd "$1" && shift
[ -d .git ] || git init -q .
git sparse-checkout set --no-cone "$@"
git cat-file -e "$commit^{tree}" 2>/dev/null ||
    git fetch -q --depth 1 --filter=blob:none https://github.com/bambulab/BambuStudio.git $commit
git -c advice.detachedHead=false checkout -q $commit

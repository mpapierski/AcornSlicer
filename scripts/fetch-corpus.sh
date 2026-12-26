#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Get the parts of the corpus that are public, as DIR/cases/NAME/part.stl:
#
#   fetch-corpus.sh DIR
#
# Our own are in the directory models of the comparison tool, and models.txt says where the others
# come from. Each has to have the digest in docs/studio-corpus.sha256. DIR/more/cases gets another
# 1,152 parts, see more-studio-parts.py. What DIR has is kept.
set -euo pipefail
[ $# = 1 ] || { sed -n '3,9s/^# \{0,1\}//p' "$0"; exit 2; }
root=$(cd "$(dirname "$0")/.." && pwd)
tool=$root/crates/plate-archive/examples/studio_parity
mkdir -p "$1"
cd "$1"

# Whether file $2 is part $1.
is() {
    local digest
    digest=$(awk -v part="cases/$1/part.stl" '$2 == part { print $1 }' "$root/docs/studio-corpus.sha256")
    [ -n "$digest" ] && [ -f "$2" ] && echo "$digest  $2" | shasum -a 256 --check --status
}

missing=0
names=()
# Part $1 from $2, with the command that follows. It gets the file to write as its last argument.
get() {
    local name=$1 source=$2 part=cases/$1/part.stl
    shift 2
    names+=("$name")
    is "$name" "$part" && return
    mkdir -p "cases/$name"
    if "$@" "$part.new" && is "$name" "$part.new"; then
        mv "$part.new" "$part"
    else
        echo "$name: not there, or not the same file any more. It came from $source" >&2
        rm -f "$part.new"
        missing=$((missing + 1))
    fi
}

for file in "$tool"/models/*.stl; do
    get "$(basename "$file" .stl)" "$file" cp "$file"
done
while read -r name file page _ || [ -n "$name" ]; do
    case $name in '' | '#'*) continue ;; esac
    get "$name" "$page" curl --fail --silent --show-error --location --retry 4 --retry-all-errors \
        --max-time 120 "$file" --output
done < "$tool/models.txt"
[ $missing = 0 ] || { echo "$missing parts are missing" >&2; exit 1; }

[ ! -d more ] || exit 0
rm -rf more.new
"$root/crates/studio/oracle/fetch-source.sh" more.new/studio '/tests/data/**/*.obj' '/tests/data/**/*.stl' \
    '/resources/model/*.stl' '/resources/calib/**/*.stl'
# DIR may have other parts, too, and those would change what is made.
mkdir -p more.new/public/cases
for name in "${names[@]}"; do
    ln -s "$PWD/cases/$name" more.new/public/cases/
done
python3 "$root/scripts/more-studio-parts.py" more.new/public more.new/studio 1 1000 more.new
rm -rf more.new/studio more.new/public
mv more.new more

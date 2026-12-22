#!/bin/sh
# Regenerates patches/oracle.patch (the tag to patched/) and patches/defined.patch (patched/ to defined/).
cd "$(dirname "$0")" || exit 1
for set in src/libslic3r:patched:oracle patched:defined:defined; do
    from=${set%%:*}; rest=${set#*:}; to=${rest%:*}
    (cd "$to" && find . -name '*.cpp' | sed 's|^\./||' | sort) | while read -r f; do
        diff -u --label "a/src/libslic3r/$f" --label "b/src/libslic3r/$f" "$from/$f" "$to/$f"
    done > "patches/${rest#*:}.patch"
done
exit 0

# Cross-model X1C validation

The goal is to reproduce specific Studio operations while keeping our
geometry checks, per-object and per-layer cache, and independent listing
readers. The [Benchy comparison](benchy-x1c.md) is one diagnostic. A
smaller total can conceal a change in feature ownership or two large
errors of opposite signs.

## Protocol

1. Freeze a development set and a separate set of unseen parts before
   judging a change. Include both real parts and threshold tests. Choose
   one representative of a family of near duplicates. The tool rejects
   identical bytes even across the split.
2. Locate the first divergent intermediate on a development part. Compare
   directly with the pinned implementation where possible. Record which
   later effects come from rounding, wall clearance, bridge contact or
   order. Keep the fixture even when the changed result is worse on one
   model.
3. Save both implementations of `compare_x1c` outside the build tree
   before evaluating the held-out split. Compare both builds to the same
   Studio listing per part, with no placement or path alignment afterward.
   Report every blocked preview. Once inspected, these cases are regression
   fixtures. Use fresh parts for the next blind comparison.

The [runner](../scripts/compare-x1c-corpus.py) shares the pinned
[Studio launcher](../scripts/studio_x1c.py) with the Benchy recovery tool.
Both use Studio 02.09.02.62, X1 Carbon 0.4 mm, PLA Basic, textured PEI,
0.20 mm layers, two Classic walls, inner first, 15% rectilinear infill
at 0°, 15% overlap and aligned seams. The candidate uses Studio routing.
Studio can rotate a part around Z during arrangement even with
`--orient 0`. The corpus adds `--allow-rotations=0` and verifies the
3MF build and component transforms. The original Benchy reference,
including its hash, remains unchanged.

Put upright STL files under `development/` and `held-out/` in a local
input directory. Use a new corpus path for the first command. Both run
commands accept prebuilt example binaries and require new result paths.

```sh
cargo build --locked --offline -p profiles --example compare_x1c
python3 scripts/compare-x1c-corpus.py freeze inputs target/corpus
python3 scripts/compare-x1c-corpus.py run target/corpus development \
    saved/baseline saved/candidate target/development
python3 scripts/compare-x1c-corpus.py run target/corpus held-out \
    saved/baseline saved/candidate target/held-out
```

The runner records SHA-256 for models, binaries, flattened presets and
listings, checks cached references, clears inherited comparison overrides
and uses the candidate's `--listings` reader on both saved files. A case
with a failed check causes a nonzero exit after the remaining cases run.
`results.json` retains per-feature area differences and sums of absolute
errors. In each successful case, `plan.json` and
`target/x1c/inspection/model.preview.gcode` are available under the
respective build name. These are inspection files. Check each separately
using the existing independent readers, for example from the repo root.

```sh
d=target/development/part.stl/candidate
g="$d/target/x1c/inspection/model.preview.gcode"
uv run --offline --script scripts/check-x1c-islands.py "$g" --plan "$d/plan.json" --spans --bridge-contacts
uv run --offline --script scripts/check-x1c-retractions.py "$g" --plan "$d/plan.json"
```

## Frozen comparison

The baseline predates [Classic curve fitting](benchy-x1c.md#fitted-classic-walls-and-monotonic-regions).
The candidate includes the single-rounded layer midpoint, exact landing
tests, fitted sparse paths and the separate walk used to score shell
openings. They are the same binaries on both splits. The local manifest
digest starts with `785f56c2de61`. Binary digests start with
`ed5f0973f28b` and `c2b35caf4ddc`. Project files and STLs stay local.
The first development run with automatic rotation was discarded after
checking the gear's 3MF transform. All table values use fixed axes.

The area columns give the symmetric difference of nominal bead footprints
summed over physical layers. The remaining columns give signed candidate
minus Studio differences. The default Shorter travel policy is independent
of these results.

| Split | Part | Layers | Previous mm² | Current mm² | Path Δ mm | Filament Δ mm | Travel Δ mm | Retractions Δ |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Development | Bracket | 80 | 12.502 | 41.609 | −14.75 | −0.524 | +116.15 | +3 |
| Development | Cube | 150 | 232.990 | 230.269 | −34.41 | −0.027 | +173.59 | 0 |
| Development | Gear | 98 | 425.906 | 601.165 | −744.78 | −24.447 | +555.76 | +218 |
| Development | Holder | 75 | 1,267.750 | 203.388 | −159.85 | −3.902 | −144.31 | +3 |
| Development | Posts | 402 | 21.877 | 10.080 | −9.52 | −0.234 | +280.50 | +1 |
| Development | Torus | 28 | 16.799 | 10.729 | +2.49 | +0.009 | +198.51 | −10 |
| Held-out | Knob | 177 | 345.365 | 340.407 | −616.93 | −22.368 | −129.20 | +13 |
| Held-out | Rounded | 128 | 117.846 | 116.405 | −0.68 | +0.219 | −7.48 | −2 |
| Held-out | Teardrop | 128 | 82.452 | 82.481 | +14.46 | +0.578 | +196.75 | −3 |

Both builds blocked the same five cases. The cone lost an island on
layer 124, the spacer lost islands on layer 228, and the all-in-one FDM
test lost islands on layer 54. The clip had an unsupported bridge. The
washer exceeded the cantilever limit on layer 26. The models were used
as supplied without reorientation or support generation. These failures
remain part of the results. The knob comparison includes **274.95 mm²**
of Studio brim, which our slicer does not generate. Only three of the
seven held-out parts yielded comparable listings and one includes that
extra feature. This is too little evidence for a broad parity claim.

All 18 saved files passed the independent island, span and retraction
checks. The nine candidate listings contained 1,266 layers, 684,960
deposits, 3,749 bridge moves and 11,858 retraction pairs. All bridge
endpoints had positive contact. The baseline had 454,250 deposits.
The increased segment count matters for throughput while fitted arcs
are still emitted as straight moves.

## First differences

**Layer midpoint.** A horizontal roof of the development holder has 374
triangles at 5.099999904632568 mm in the STL. Rounding both bounds before
averaging gave 5.100000381469727 mm. That difference of one float step
prevented the coplanar policy from seeing the roof. It moved the top from
layer 26 to 25 and merged the side bridges with the centre strap on layer
21. In the intermediate build a bridge start missed contact by 36.94 µm.
Trimming along that row within its optional region could not restore it.
[Studio computes the midpoint before the float conversion](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObjectSlice.cpp#L37-L54).
[Contours](../crates/slicer/src/stages.rs) now uses the integer bottom
and top heights, casting once. A [two-island test](../crates/slicer/tests/flow.rs)
checks one float step below, on and above the cut for equal and unequal
first-layer heights and for two coplanar policies.

**Turns after walls.** The bracket lost three sparse turns. On layers
52, 55 and 58 the trial's original connectors cleared the fitted walls
by 331.27, 333.25 and 333.42 µm. All three are below the 334 µm
clearance derived for these beads. The corresponding *arc portions* of
Studio's listing clear those walls by about 337.90, 338.73 and 341.73 µm.
One other Studio shortcut on layer 52 violates clearance. Our sweep
checks the raw polygonal connector before the whole-chain fit can test
those arcs. Retaining the veto here is conservative. A future change
should compare a fitted proposal and its fallback against the same
walls, mask and crossing checks. On the gear, inner plus outer wall
disagreement fell from 312.0 to 144.4 mm² while sparse disagreement
grew from 173.7 to 618.5 mm². The final walk lost 201 turns. This
observation alone does not establish a common cause for every lost turn.

**Numerical policy.** For a 10 mm square whose lower edge rises 1.75 mm,
the pinned C++ and Rust offsetters agreed on all twelve pre-cleanup
vertices. A vertical intersection at x = 21000 on the 10 nm grid gives
y = 24994.5. Studio's Clipper rounds to 24995 and Clipper2 rounds to
24994. That step persists through the Classic wall and fill openings.
At a hypothetical row x = 1.027 mm both crossing routines agree for
identical input segments. The two different input segments give 1145
and 1144 µm. An upward translation of 0.44 µm also separates the
projected sparse free ends, even at 100 times the working precision.

The [seven-operation fixture](../crates/slicer/src/geometry/fine/offset.rs)
also includes a 23 mm control with a 3.10 mm rise where globally changing
tie rounding produces a new error. In 12,880 synthetic variants, 311
differed at one or more intermediate boundaries. Isolated changes to
the intersection expression order, scanline rounding and fused operations
reproduced the locally compiled reference on that family. Disabling
contraction in the C++ build changed eight oblique cases. The shipping
compiler flags are unknown. No dependency or global precision change
was made.

**Contact and fit thresholds.** The point-to-track overlap predicate
uses exact signed projections and integer comparisons at the caps and
interior. This removes a false overlap when a diagonal bank is reversed.
At 424, 425 and 426 µm separation, beads with summed radii of 425 µm
join only in the first case. A separate [turn fixture](../crates/slicer/src/connect/fit.rs)
straddles Studio's 40 µm chord tolerance with a 1 µm change in height.
The [exposed-edge test](../crates/slicer/src/bridge/candidates/air.rs)
accepts a rounding-cell boundary for an angle vote. Actual bridge
contact requires strictly positive overlap. Both policies are deliberate.

# Cross-model X1C validation

The goal is to reproduce specific Studio operations while keeping our
geometry checks, per-object and per-layer cache, and independent listing
readers. The [Benchy comparison](benchy-x1c.md) is one diagnostic. A
smaller total can conceal a change in feature ownership or two large
errors of opposite signs.

The sections below describe earlier versions of our own algorithms, when
**Shorter travel** was the default and we had no brims. Imported and built-in
processes now use ports of Studio's algorithms. [Bambu Studio parity](studio-parity.md#state)
has their current state on the Benchy and 106 parts.

The [last comparison](#sampling-the-expanded-bridge-boundary) of our own
algorithms covers 104 parts in addition to Benchy. It includes every case that
failed a geometry check.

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
One other Studio shortcut on layer 52 violates clearance. In that run
the sweep checked the raw polygonal connector before the whole-chain
fit could test those arcs. On the gear, inner plus outer wall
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

## Clearance after fitting

The [pinned sweep](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L1426-L1658)
selects turns before [layer simplification](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/LayerRegion.cpp#L1085-L1099).
For Classic with wall simplification and Studio connections,
[Sparse walk](../crates/slicer/src/connect.rs) now records each chosen
return and both free ends. Bridge direction uses the provisional walk.
Shell start scoring uses the walk after bridge and rim placement.
Neither stage reads printable wall paths directly. Masks still carry
changes in wall shape, overlap and material boundaries by value.

[Fit sparse paths](../crates/slicer/src/connect/fit.rs) keeps our extra
clearance rule. Both fitted chords and retained turn segments must clear
the actual walls and stay in the original sparse mask. A crossing rolls
back the fit before clearance is checked again. A failed return exposes
its two outer anchors in traversal order. The stage refits the remaining
raw fragments, removing at least one link per retry. A shared point from
rounding two hits to the same micrometre requires both adjacent turns to
be split together. Free ends retain their intended wall overlap.
Landing and span checks use the deposited paths. Separate strokes,
explicit link limits and profiles without Classic fitting retain their
previous behaviour.

The regression tests cover a 320 µm guard with the wall shifted by 1 µm,
a 300 µm² hole smaller than the offset debris filter, a submicrometre
corner crossing hidden by integer clipping, and a crossing that would
restore an unsafe raw turn. On a straight block the [cache test](../crates/slicer/tests/bridges.rs)
changes wall deviation from 6 to 12 µm and back. The two walks and
bridge expansion stay cached while active clearance checks rerun.

### Results on 17 parts

The previous build is the candidate in the first table. All 14 original
parts are now regression cases. A bit adapter, box latch and locking
bracket were held back from this change. Both builds produced listings
for 12 parts. The five blocked cases above were unchanged. Eight of the
12 candidate listings were byte-identical to their previous versions,
including the adapter and locking bracket. The following four changed.

| Part | Turns before → after | Vetoed | All features, mm² before → after | Sparse only, mm² before → after | Path Δ mm | Filament Δ mm | Travel Δ mm | Retractions Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Bracket | 621 → 624 | 0 | 41.609 → 9.633 | 46.505 → 5.609 | +2.08 | +0.034 | +114.01 | +2 |
| Gear | 1,146 → 1,262 | 85 | 601.165 → 350.013 | 618.506 → 277.430 | −345.01 | −11.228 | −39.88 | +116 |
| Holder | 1,573 → 1,576 | 5 | 203.388 → 105.948 | 163.550 → 43.498 | −90.36 | −1.599 | −136.05 | +2 |
| Box latch, held out | 957 → 1,003 | 41 | 524.456 → 113.986 | 679.244 → 129.881 | −202.72 | −6.778 | +276.76 | +34 |

We matched the 1,608 gear strokes by scanline and axial overlap, then
compared the pairs of stroke ends joined in each listing, independent of
traversal direction. The number of Studio links reproduced rose from
1,089 to 1,248 of 1,347. The new walk recovered 167 and lost eight.
There are still 99 missing links and 14 extra. Of the 99, 78 had a
matching earlier polygonal return that missed the 334 µm wall guard.
Substituting the reference arc **in the distance calculation only** left
68 below the limit against the same fitted walls. On layer 41 a different
choice was already visible in the expanded bridge mask. The lower guide
lay at X 133.428 mm, the sparse boundary at 133.028 mm and the return
at 132.824 mm. Studio has a shoulder at 132.927 mm near Y 128.714 mm.
Changing only the arc fitter cannot recover that missing contour.

All 24 listings passed the independent island, span, bridge contact and
retraction checks. The 12 new files cover 1,598 layers, 819,372 deposits,
3,879 bridge moves and 12,571 retraction pairs. The earlier files contain
812,233 deposits, 3,847 bridge moves and 12,725 pairs. Both Benchy routes
gave byte-identical files to their previous versions. The 875 selected
Benchy returns all passed clearance, so Benchy alone would have missed
this failure mode.

## Arc selection before clearance

We compared the [Rust fitter](../crates/slicer/src/classic/arcs.rs) to
the pinned [circle construction](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Circle.cpp#L43-L56),
[direction test](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Circle.cpp#L303-L331)
and [greedy arc selection](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ArcFitter.cpp#L45-L88).
An isolated C++ probe ran the source methods with adapters for their
surrounding point and line types. Two committed tests check the choice
of arc before the later G1 conversion or any wall checks.

* On a 1 mm radius, 12-edge right semicircle traversed counterclockwise,
  the middle angle is exactly zero. Studio ends its first arc at vertex
  11. Reversing the path or rotating it 180° gives vertex 12. The strict
  angle test matters even when the candidate fits the radius tolerance.
* On a 1,176 µm semicircle with its middle vertex displaced by 1 µm,
  Studio stores a centre offset of 40.70 µm on its 10 nm grid and keeps
  the unrounded radius of 1,176.704225 µm. This changes peak deviation
  from 40.000411 to 39.996186 µm. The Rust fitter now makes the same
  selection on both sides of that threshold. The 36 rounded chords
  still require 40.038887 µm. At 40 µm our independent two-way distance
  check keeps the original polyline. A valid circle alone cannot
  establish clearance for a different set of emitted segments.

This pass added four unseen parts to the previous 17. Both builds
accepted the disc and sensor and blocked the mount for a cantilever on
layer 20 and the diamond for missing islands on layer 1. We kept the
verified arc decisions despite the footprint difference rising from
340.407 to 340.742 mm² on the knob and 13.367 to 13.659 mm² on the sensor.

The diamond has a 0.20 mm wide first cross-section. Its first local
deposit would occur at Z 0.40 mm. [Studio's initial layer repair](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObjectSlice.cpp#L945-L1041)
checks for empty insets and can replace a thin section from a nearby
layer. The observed first wall is consistent with that repair. Our
slicer still reports the missing island. We leave any expansion of the
source footprint to a separate repair policy. The comparison tool now
checks preview eligibility before comparing the viewer's sequential
layer numbers to physical layer numbers, so it reports the geometry
failure directly.

## Ordering sibling perimeters

[Studio centres the mesh](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L76-L95)
and [starts each sibling search at the local origin](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PerimeterGenerator.cpp#L453-L485).
Our [Studio order stage](../crates/slicer/src/planning/studio.rs)
now includes the immutable mesh bounds centre in its settings and
starts each search there, preserving the special root for thin walls.
The [regression fixture](../crates/slicer/tests/routes.rs) has holes at
X 6 and 20 mm on a 40 × 24 mm block. The central hole wins under three
translations of the STL coordinates. Moving the object on the plate
reuses the order. The default Shorter travel policy is unchanged.

We froze three more unseen parts for this change. Both builds admitted
the countersink, blocked the controller for an unsupported bridge and
blocked the display for a cantilever on layer 9. **15 of 24** cases
produced listings in both builds. All nine failures were unchanged.
Ten pairs of files were byte-identical. Independent listing replay
confirmed the same deposits in the five changed pairs below. Deltas
are signed against the same Studio listing for each part.

| Part | Travel Δ mm before → after | Retraction pairs Δ before → after |
| --- | ---: | ---: |
| Cube | +173.594 → +214.509 | 0 → +1 |
| Holder | −136.053 → +613.407 | +2 → +5 |
| Knob | −129.188 → −58.706 | +13 → +33 |
| Sensor | +895.639 → +122.441 | +23 → +23 |
| Countersink, held out | +1.362 → +5.778 | −27 → −26 |

On the holder the order of the holes now agrees with Studio on layer
13. All three listings enter from (141.815, 106.917) mm. Both local
builds start the right hole at (131.038, 155.548) mm. Studio starts it
at (132.678, 115.059) mm. The resulting approach and trip between holes
measure 49.81 and 41.17 mm locally, compared with 12.24 and 9.75 mm
in Studio. The previous left-first order masked the seam discrepancy.
Layers 12–24 account for +860.278 mm of the +749.460 mm net change.
The two local builds have identical wall runs, including their opening
points, on all 75 layers when visit order is ignored.

The 30 saved listings passed independent island, span, bridge contact
and retraction checks. Each build covers 1,715 layers, 859,095 deposits
and 4,084 bridge moves. Retraction pairs rose from 13,100 to 13,125.
Both Benchy listings were byte-identical before and after the origin
change.

## Aligned seam controls

The holder has 50,908 triangular faces. Two geometric edges each occur
four times. The old visibility stage skipped reduction on this mesh.
Studio's [edge matching](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/admesh/connect.cpp#L179-L225)
consumes pairs in file order. Its [fan traversal](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/admesh/shared.cpp#L35-L133)
assigns distinct vertices to disconnected fans. There are 25,434 unique
positions and 25,438 fans. An independently exported Studio 3MF confirmed
that vertex count and the order of the input triangles. Its listing had
different bytes but the same outer wall openings. All measurements below
use the original frozen listing.

We compiled the pinned C++ methods with small vector and serial execution
adapters. The controls isolate individual operations. They do not execute
Studio's complete import, object transform or ray intersection code.

* With the same coordinates before collapse, all 15,932 expanded
  triangles matched the Rust proxy byte for byte. Two boxes touching
  along an edge gave the same 16 triangles after reducing 24 faces.
  The original mesh remains authoritative for slicing and validation.
  Open or inconsistently wound meshes still bypass reduction.
* On that reduced mesh, the previous sampler displaced 311 of 30,000
  points. [Studio's area map](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/TriangleSetSampling.cpp#L24-L62)
  keeps the last face at a repeated key. Matching that rule and the
  vector operations reproduced all sampled positions and normals.
  Collinear faces retain finite zero normals. A grazing box fixture
  distinguishes two [hemisphere rays](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode/SeamPlacer.cpp#L135-L184)
  previously counted together. Visibility is 0.96 instead of 1.
* The [seam search](../crates/slicer/src/seam/index.rs) matched
  [Studio's traversal](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/KDTreeIndirect.hpp#L80-L185)
  on 1,642 synthetic queries. Alignment keeps the first tied point.
  The closest-point lookup for an inset replaces an equal distance.
  Replaying the holder candidates isolated no change from these ties.
* [Studio reads external flow from the region](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode/SeamPlacer.cpp#L534-L626).
  With a 0.420 mm regional width and 0.379 mm deposited width, a 0.600 mm
  edge receives no midpoint. A point 0.040 mm inside the lower material
  has 0.012 mm of overhang at 0.20 mm layer height. The cache regression
  covers separate bed and normal width edits, a warm visibility field
  and undo.

### Results on 28 parts

We held back a cap, coupling, cover and screw before comparing the two
builds. Both admitted 17 of 28 parts. They blocked the same nine previous
cases and two more cantilevers, the coupling on layer 61 and cover on
layer 51. The cap and screw yielded identical files before and after the
change. Their footprint differences measured 783.762 and 98.915 mm²,
with travel deltas of +1,162.175 and −41.082 mm. Fourteen of 17 file
pairs were byte-identical. An isolated visibility build reproduced all
three changed files byte for byte, before the width and tie corrections.

| Part | Footprint difference mm² before → after | Travel Δ mm before → after | Retraction pairs Δ before → after |
| --- | ---: | ---: | ---: |
| Gear | 350.030 → 350.018 | −39.869 → +342.648 | +116 → +149 |
| Holder | 105.955 → 105.948 | +613.407 → +191.144 | +5 → +2 |
| Teardrop | 82.481 → 82.482 | +196.755 → +195.746 | −3 → −3 |

The smaller holder travel error conceals two misplaced seams. On layer
13, both outer wall openings are now near Y 155 mm, while Studio places
both near Y 115 mm. Their distances to Studio are 39.85 and 43.17 mm.
Previously the second opening differed by just 0.015 mm.

The gear shows the opposite effect. Its 195 outer wall runs have the
same visit correspondence in the three listings. The sum of distances
between their start points and Studio's fell from 2,259.157 to
381.885 mm. On layer 20, the second run now starts 0.097 mm from
Studio's opening, previously 30.662 mm. Across the 292 transfers between
walls, travel rose by 338.030 mm. The change in XY departure after wiping
accounts for 244.138 mm of that increase. This is why the total alone
cannot tell us which seam is correct.

All 34 saved part listings passed the independent island, span, contact
and retraction readers. Each build covers 2,272 layers and 5,067 bridge
moves. The revised build had 1,253,453 deposits and 14,960 retraction
pairs, against 1,253,466 and 14,930 previously. The two Benchy listings
were unchanged.

## Coordinates of the visibility mesh

The preceding controls supplied the same input vertices to both
implementations. A separate check against the exported 3MF confirmed
that the holder's 152,724 input corners occur in the same order and have
the same single-precision positions after subtracting the volume centre.
The next operation differs from simply adding that rounded centre back.

1. [ModelVolume](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Model.cpp#L3527-L3543)
   keeps the double-precision translation on the volume. The
   [mesh transform](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/admesh/stl.h#L372-L379)
   restores vertices through that translation before edge collapse.
   The test box spans X 0.1 to 2.1 mm. Its minimum becomes 0.1000000685 mm
   instead of 0.1000000238 mm. In isolation this change affected 91 of
   315 initial perimeter choices on the holder.
2. [Global occlusion](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode/SeamPlacer.cpp#L726-L768)
   applies [the object's XY transform](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Print.hpp#L421-L422)
   after reduction. The offset uses the full transformed volume bounds
   and truncates on the 10 nm grid. Visibility queries subtract this
   origin and the inspector adds it back. The origin participates in the
   visibility fingerprint. Plate XY stays downstream. We keep Z in source
   coordinates and apply the vertical offset to the score query, so
   changing Z does not invalidate the visibility field.

On the holder the [revised visibility code](../crates/slicer/src/seam/visibility.rs)
matched all 47,796 expanded vertices after the transform in the isolated
control. Of 30,000 position and normal pairs, 29,971 matched byte for
byte and 29 differed only in the sign of a zero component. Both signs
have the same seam fingerprint. This control stops before ray traversal.

### Results on 31 parts

We held back the enclosure, magnet mount and stage before testing the
coordinate change. Both frozen builds admitted 19 of 31 parts. The same
11 earlier cases remained blocked and the magnet mount triggered
`UnsupportedBridge` in both builds. Eighteen of the 19 comparable pairs
were byte-identical across builds, including the enclosure and stage.
The table gives the symmetric footprint difference and signed motion
deltas against Studio.

| Part | Footprint difference, mm² | Travel Δ, mm | Retraction pairs Δ |
| --- | ---: | ---: | ---: |
| Enclosure | 407.742 | −45.689 | +77 |
| Stage | 201.823 | −1,251.264 | +1 |
| Holder before | 105.948 | +191.144 | +2 |
| Holder after | 105.994 | +218.620 | +18 |

On holder layer 13, the left hole's outer wall now starts at
(122.929, 115.009) mm, within 0.009 mm of Studio's (122.930, 115.000).
Its previous error was 43.174 mm. The right hole still starts 39.846 mm
from Studio's opening. Across the whole holder, travel between walls
increased by 488.015 mm. Other moves offset most of that increase,
leaving 27.477 mm more travel and 16 more retraction pairs. We retained
the transform because the independent mesh and sampling controls verify
the intermediate result. The remaining seam discrepancy is unresolved.

All 38 part listings passed the independent island, span, bridge contact
and retraction checks. Each build covered 2,497 layers and 7,955 bridge
moves. The revised build had 1,802,302 deposits and 18,235 retraction
pairs, against 1,802,328 and 18,219 previously. Both Benchy routing
policies produced the same bytes as before the coordinate change.

## Preparing narrow contours

We replayed 573 narrow-island inputs captured before the variable-width
diagram on Benchy. An isolated control compiled the pinned
[Clipper offsets](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ClipperUtils.cpp#L273-L300)
and [Arachne simplification](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Arachne/WallToolPaths.cpp#L49-L160)
with small point, line and polygon adapters. The comparison used the
same input polygons on both sides. It does not prove Studio generated
identical masks from the mesh. The control includes collinear removal
and union. It omits the upstream displacement of near intersections
and the subsequent area filter.

The [Rust pass](../crates/slicer/src/geometry/fine/outline.rs) retains
10 nm units through the offsets, preserving their scan order for the
first simplification. It sums the signed area of successive shortcuts
and checks its equivalent triangle height. The [scaled constants](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Arachne/WallToolPaths.hpp#L19-L21)
truncate to 49,999 and 2,500 units. The first and last offsets are
−1,249 units. The intermediate offset is +2,498 units. On a shelf
0.60 mm long with two interior points 20 µm high, retaining the second
point avoids cutting off a representative height of 26.67 µm. Both
points may be removed at 17 µm. The regression fixtures include both
sides of the flatness, length and deviation thresholds.

* With identical offset vertices, the two simplifiers agreed on all
  573 inputs. Using our offsets, 81 inputs differed on the working grid
  before simplification. Clipper 6 and Clipper2 can choose different
  intersection coordinates.
* On the public micrometre grid, the earlier wall simplifier disagreed
  with the control on 349 inputs. The revised pass disagreed on 18
  before removing collinear sites, three after removing them on union
  output and one after also removing them on union input. The outstanding
  example has 4,045 vertices in the offset control and two differing
  positions among the final 101 sites.
* We retain the offset contour if a proposed reduction changes winding,
  crosses another edge or cuts off a hole. Each generated chain still
  has to fit in the original material. Only the version of the existing
  Narrow strokes stage changes for this operation. The two-object
  [cache fixture](../crates/slicer/tests/vertical_shell.rs) checks
  reuse across density, floating-shell and routing changes.

## Ray traversal and bridge priority

We [partition the visibility mesh](../crates/slicer/src/seam/visibility/ray.rs)
in the same order as the pinned
[AABB tree](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/AABBTreeIndirect.hpp#L308-L439).
The KD tree and bounding boxes share the lower-median selector.
Coincident triangles on the reduced mesh can have opposite normals.
The first triangle at a tied single-precision distance determines
whether the ray is blocked. On the holder, order alone left 31 wrong
blocked states. Changing the intersection test and distance alone left
19. Together the changes matched all 750,000 rays on each of the
holder, gear and torus by direction, first-hit index, float distance
and occlusion. The isolated C++ control used identical reduced meshes
and samples, including Rust-generated inputs for the gear and torus.
It also checked both signs of the strict determinant threshold.

On the fixed holder candidates, 155 visibility values changed for
the right hole without changing an initial winner there. One exterior
choice changed on layer 74. The earlier alignment discrepancy remains.

The [bridge expansion](../crates/slicer/src/bridge/expansion.rs) now
retains separate accepted masks until all the seeds have been processed.
[Studio](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3583-L3616)
inherits the direction of the first colliding seed. In the regression
fixture, A1, B and A2 are three separate islands. X is 7 mm from A1
and 1 mm from both B and A2. At 0.45 mm pitch B wins. Grouping by angle
too early would let A2 inherit A1's priority. At 0.30 mm pitch neither
collides. This correction leaves the Benchy bridges unchanged.

### Results on 34 parts

The 31 existing parts were joined by a held-out junction box, wheel and
wing nut. The same 21 of 34 parts passed before and after the changes.
Both builds blocked the same 12 previous cases and the junction box
with 11 unsupported bridges. Seventeen comparable parts had smaller
footprint differences. The knob and lock increased by 0.197 and
0.013 mm². The rounded part and disc produced byte-identical files.

| Part | Footprint difference mm² before → after | Travel Δ mm before → after | Retraction pairs Δ before → after |
| --- | ---: | ---: | ---: |
| Wheel | 387.114 → 385.899 | +216.865 → +232.372 | +39 → +41 |
| Wing nut | 6.157 → 5.866 | +8.601 → −7.364 | 0 → 0 |
| Holder | 105.994 → 98.688 | +218.620 → +252.454 | +18 → +18 |
| Enclosure | 407.742 → 398.441 | −45.689 → −147.228 | +77 → +74 |
| Gear | 350.018 → 348.488 | +342.648 → +303.831 | +149 → +152 |

Across the 21 parts the sum of footprint differences fell from
3,397.338 to 3,343.796 mm². Summing absolute per-part differences,
extruding path fell from 1,527.787 to 1,509.165 mm and retraction pairs
from 441 to 435. Filament increased from 53.201 to 53.831 mm and travel
from 4,814.521 to 5,051.040 mm. The independent readers verified all
42 part listings. Each build covered 2,597 layers and 8,257 bridge
moves. The revised build had 1,929,846 deposits and 20,212 pairs against
1,927,496 and 20,202 previously.

## Top spacing and gap order

The [Benchy measurements](benchy-x1c.md#top-spacing-and-classic-gap-paths)
separate four builds. We used the same stages on the other parts. All
source comparisons below use Studio v02.09.02.62.

### Top spacing before inserting gaps

[Studio](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L3654-L3748)
assembles the initial monotonic rows to measure their spacing coverage.
With `monotonic_travel_into_wall = 0%`,
[short links](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ExtrusionEntity.hpp#L671-L716)
are straight, with an inclusive Euclidean limit of three widths.
[Coverage](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ExtrusionEntity.cpp#L60-L107)
includes each child of that temporary collection with its own flat ends.
It includes links that have zero extrusion. Filling the resulting
pockets can change the eventual sequence of moves.

In Slices, [Top spacing links](../crates/slicer/src/skin/monotonic/sweep.rs)
has two outputs. Only the link segments enter Unfilled top alongside
the original rows. Only the initial row permutation enters Studio
ordering. The links cannot contribute material, support, or instructions
to the printer. Other routers keep their own choice of approach. A
change of routing policy reuses the initial sweep and the gap geometry.
We keep links inside one pass because unrelated surfaces can share a
layer in our representation. Studio can also link adjacent islands
within a known parent surface. Nonzero travel-into-wall compensation
remains outside the supported profile.

Unfilled top keeps a 10 nm outline for gap tracing and projects a copy
for inspection. The stage hash includes the original outline. In the
threshold test a 376.90 µm pitch requires 45.228 µm clearance. Pockets
45.20 and 45.40 µm wide have identical previews. Only the second
produces a path. Other tests cover the inclusive 3-width distance, a
1 µm change across it, pass boundaries, flat ends and unchanged rows.

### Classic gap controls

* **Spur pruning.** The [axis](../crates/slicer/src/classic/axis.rs)
  now reconnects surviving branches in seed order. Ordered centre
  lines matched an isolated C++ control on 40 of 40 synthetic T and
  cross slots, up from 38. None of the 1,058 Benchy components in this
  control required reconnection. These comparisons used our own input
  polygons, Boost Voronoi and adapters for the Studio geometry types.
  They do not establish that both slicers produced identical polygons.
* **Junctions.** The [upstream trace](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Geometry/MedialAxis.cpp#L484-L579)
  reuses a temporary polyline. Its [clear operation](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Polyline.hpp#L265-L268)
  can leave the previous tip flag set. This added 4.622 mm of raw
  centre lines over eight Benchy components against a control resetting
  that flag. In a separate two-crossbar fixture it moved a junction
  800 µm through a 200 µm neck with about 632 µm of spacing. Our
  regression test requires the centre line to stop at the junction.
  It makes no claim about the full bead envelope.
* **Widths.** [VariableWidth](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/VariableWidth.cpp#L101-L233)
  can end a run even when adjacent mean widths project to the same
  micrometre. We retained the two missing boundaries in 3,395 fragments
  across 969 open axes. The boundaries survive reversal, arc fitting,
  flat-end coverage and routing. Layer 121 now visits the two arms
  in Studio's order. Of 184 comparable pairs of gap arms sharing a
  start, 25 still appear in the opposite order, down from 26.
* **Search.** Given the same inputs, an isolated Studio search matched
  all 820 recorded island calls, including reversal flags. A separate
  36,000-case synthetic comparison exposed 1,115 differences on tangent
  splits. At large distances, adding the source epsilon to a squared
  distance in Studio units rounds away. The [index](../crates/slicer/src/planning/studio/index.rs)
  reproduces that test. Closed loops present two coincident positions
  to the search. Emission keeps the directed opening and actual exit.
  Neither correction changed those 820 Benchy searches.

An additional input-only replay changed the search positions of 3,381
open fragments using pre-rounding Rust axes, holding island ownership,
the original fragment list and previous exits fixed. It corrected 12
of the original 26 arm reversals and introduced three. A 0.15 µm
separation of two endpoints explains a different tree split on layers
149, 157 and 158. This experiment used reconstructed split positions.
The listing does not expose Studio's native coordinates. These changes
are excluded from the reported production measurements.

### Results on 37 parts

The three new held-out parts were frozen before applying the changes.
The two builds admitted exactly the same 24 of 37 models. The other
13 retained the same geometry warnings. All 48 emitted part listings
passed the independent checks, covering 2,788 layers and 8,883 bridge
moves per build. The new build had 2,024,543 deposits and 21,279
retraction pairs, against 2,025,204 and 21,211 previously.

| New part | Footprint difference mm² before → after | Travel Δ mm before → after | Retraction pairs Δ before → after |
| --- | ---: | ---: | ---: |
| Cable clip | 9.0585 → 9.0157 | +19.843 → +21.024 | 0 → 0 |
| Pin | 3.4175 → 3.4172 | −51.799 → −50.853 | −1 → −1 |
| Coin slot | 158.5909 → 158.5397 | −124.333 → −107.740 | −8 → −4 |

Across all 24 comparable parts the footprint difference fell from
3,514.863 to 3,514.057 mm². Seventeen improved, two were unchanged and
five increased. The increases were gear 0.268, stage 0.131, knob 0.048,
torus 0.003 and lock less than 0.001 mm². The gap footprint difference
fell from 276.037 to 262.090 mm². Each other feature's total stayed
the same to five decimal places.

| Sum of absolute errors | By part, before → after | By layer, before → after |
| --- | ---: | ---: |
| Extruding path, mm | 1,515.832 → 1,523.287 | 3,298.170 → 3,213.736 |
| Filament, mm | 55.620 → 55.992 | 121.387 → 120.955 |
| Travel, mm | 5,247.015 → 5,339.126 | 21,673.733 → 21,549.413 |
| Retraction pairs | 444 → 478 | 1,106 → 1,108 |

Three parts were also sliced with both intermediate builds. These
comparisons explain why aggregate errors can move in opposite directions.

* **Holder.** Signed travel went from +252.454 to +386.225 mm while the
  sum of absolute layer errors fell from 1,899.056 to 1,802.430 mm.
  The Classic routing changes alone accounted for +103.615 mm. Layer
  71 contains no gap paths. Its seven islands were previously visited
  in reverse order. The new order agrees with Studio on all seven,
  changing travel from 274.835 to 334.331 mm against 315.907 mm.
* **Gear.** On layer 45 all 362 top rows paired uniquely with Studio
  to within 6 µm at both ends, but 199 ran in the opposite direction.
  This difference exists before spacing subtraction. Adding the links
  changed the gap path delta from +16.448 to +1.274 mm while increasing
  the gap footprint difference from 6.754 to 8.482 mm².
* **Stage.** On layer 77 all 440 top rows matched Studio in direction
  and sequence, with endpoints within 25 µm. Adding the links reduced
  gap footprint disagreement from 4.525 to 1.873 mm². The whole-layer
  footprint difference fell from 1.283 to 0.925 mm², still above
  0.795 mm² in the original build.

## Top contours and Classic bead widths

### Where the top order first differed

A replay of 172 top passes from the gear, holder, stage and Benchy
separated the clipped lines, their precedence graph and the route
search. The C++ probes extracted the relevant functions from the
pinned source. They used small scalar vector adapters in place of
Eigen. These are controls on common inputs. Studio's own intermediate
geometry is unavailable from a listing.

* **Contour links.** The 362 exposed rows on gear layer 45 paired
  uniquely within 6 µm at both ends. The old graph missed four
  precedence edges. One sloping inner contour connected rows whose
  projected spans missed by 49 µm. Following
  [Studio's contour walk](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L1060-L1285)
  kept 106 regions and changed the edge count from 102 to 106.
  Eligible starts fell from 31 to 28. With the same row endpoints,
  the isolated Studio search and Rust then matched all 362 positions
  and directions in the reference listing. Previously 48 positions
  and 163 directions matched. No recorded pass needed the interval
  fallback. It remains available when crossing counts disagree.
* **Route cost.** With identical input graphs, both searches agreed
  on all 1,504 candidate routes in the 29 multi-region passes. A
  separate set of 5,000 fan-outs, endpoint permutations and disconnected
  regions exposed 120 different final routes. A 400 µm transfer became
  0.399999976 mm after Studio's single-precision conversion from 40,000
  ticks. Converting directly from micrometres gave 0.400000006 mm.
  The [working-grid calculation](../crates/slicer/src/skin/traversal/ant.rs)
  matched all 5,000 with the arm64 C++ build. Disabling floating-point
  contraction changed one C++ result. Rust subtracts outer endpoints
  before converting to float so a large translation cannot change the
  route. Studio's absolute-coordinate conversion can change it.
* **Necks and notches.** At 400 µm pitch a 398 µm neck divided the
  inner contour into two. Studio's [pinch pass](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L1288-L1375)
  split the middle stroke, giving six paths. A 402 µm neck gave five.
  Both covered 19.8 mm. A one-sided notch retained a whole row because
  the two intersections return along the same contour. The
  [regression](../crates/slicer/src/skin/monotonic.rs) checks both
  scan axes and an off-centre neck. An ambiguous crossing leaves the
  original stroke intact. [Consecutive touching pieces](../crates/slicer/src/planning/monotonic.rs)
  in a Studio pass expose just the outer ends to gap insertion. The
  individual stroke IDs remain available for coverage and inspection.

### Native gap runs

[VariableWidth.cpp](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/VariableWidth.cpp#L101-L213)
groups the taper on the 10 nm grid, then adds the correction for rounded
ends to the length-weighted spacing. At 200 µm layer height, a spacing
of 390.55 µm gives 433 µm after rounding. At 201 µm it gives 434 µm.
Rounding spacing and correction separately gave 434 µm for both.

The [width calculation](../crates/slicer/src/bead.rs) rechecks each
subdivision in seed order. In a T-slot the fifth of six nominally equal
pieces exceeded the tolerance by a few floating-point units. The source
inserted another vertex at (12500, 23749) in 10 nm units. In 5,000
generated tapers around exact multiples of 50 µm, this calculation
resolved 768 disagreements. All 61,132 native runs matched in the probe.
Four collapsed to points on projection and produced no physical moves
or search keys. The remaining 61,128 matched in endpoints and width.

On identical medial axes, all 3,395 open Benchy runs and 317 runs on
71 T-slot and cross-shaped controls agreed with the isolated C++ code.
The single rounding removed 307 errors of 1 µm on the open Benchy
runs. This leaves upstream axis construction and the existing
[tip guard](#classic-gap-controls) as separate questions.

[GapTrace](../crates/slicer/src/classic/trace.rs) publishes deposited
geometry and search anchors separately. Filtering retains their shared
indices. Only the Studio search reads the original open endpoints.
Coverage, contact and viewport buffers use projected geometry.
The inspector reports the complete producer fingerprint, open runs,
contour dependencies, splits and interval fallbacks. Geometry and
routing stay independent of filament diameter and the extrusion multiplier.

### Results on 41 parts

The 37 retained parts and four further holdouts were run with the
same profiles. The four were frozen before the changes to contour
order and gap runs. Their listings were generated after freezing the
candidate. The subsequent pinch test used the same set again. Splitting
pinched rows left all 27 comparable files and both Benchy files
byte-identical. The threshold fixtures exercise a case absent from
those listings.

| New part | Footprint difference mm² before → after | Travel Δ mm before → after | Retraction pairs Δ before → after |
| --- | ---: | ---: | ---: |
| Clamp | 8.09479 → 8.09475 | +128.037 → +128.037 | 0 → 0 |
| Fitting | 1.45102 → 1.45102 | +11.315 → +11.315 | −2 → −2 |
| Sample | 307.65939 → 307.66339 | +68.331 → +60.908 | −6 → −8 |
| Tire | Detached islands on layer 2 in both builds | — | — |

The same 14 parts stopped with the same geometry warnings. The
independent readers checked 3,003 layers per build for the other 27.
Deposits changed from 2,039,663 to 2,039,619, retraction pairs from
21,923 to 21,906 and bridge moves from 9,301 to 9,297. No emitted
bridge move missed contact. Footprint disagreement went from
3,831.263 to 3,829.445 mm². Twelve improved, twelve were unchanged
and three increased. The increases were sample 0.0040, sensor 0.0002
and countersink 0.00005 mm².

| Sum of absolute errors | By part, before → after | By layer, before → after |
| --- | ---: | ---: |
| Extruding path, mm | 1,573.675 → 1,575.420 | 3,271.357 → 3,266.484 |
| Filament, mm | 58.774 → 58.827 | 124.019 → 124.035 |
| Travel, mm | 5,546.808 → 5,354.287 | 22,001.548 → 21,818.986 |
| Retraction pairs | 486 → 473 | 1,124 → 1,105 |

Four parts also ran against the intermediate builds. These use the same
source operations as the [Benchy comparison](benchy-x1c.md#top-contour-order-and-classic-bead-widths).

* **Gear.** The top contour changes corrected layer 45's entire row
  sequence. Gap footprint disagreement on the part fell from 172.005
  to 168.263 mm² in that step, while the signed travel difference grew
  from +299.469 to +338.407 mm. The final values were 168.254 mm² and
  +334.523 mm. Layer 98's top segment sequence remained unchanged.
* **Wheel.** Working-grid gap paths took the signed travel difference
  from +288.230 to +123.943 mm. Adding the top order changes took it
  to +89.001 mm and reduced gap disagreement by 4.276 mm². The final
  travel difference was +88.999 mm. The absolute extrusion length
  difference grew from 5.616 to 11.502 mm.
* **Wing.** Changing the gap geometry affected later bridge coverage.
  Bridge disagreement went from 2.044 to 1.042 mm² before the top
  order changes. The final build made one more retraction than Studio.
* **Sample.** Working-grid gaps increased overall disagreement by
  0.00393 mm². The subsequent top order change accounts for the
  7.422 mm reduction in travel and two fewer retractions. Bridge
  disagreement remained 300.852 mm² throughout.

## Automatic bridge guide directions

The [Studio vote](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3177-L3259)
samples a proposed bridge's open contours. Each sample votes for a
direction perpendicular to the nearest guide. Reversing a horizontal
guide can change this vote even when its endpoints occupy exactly the
same places. The comparison separates clipping, search, sampling,
voting and the later check against deposited material.

### Clipping open guides

On gear layer 94, one of twelve clipped guide segments pointed left
where Studio pointed right. It ran from X 48.25478 to 48.50355 mm at
Y 34.888 mm. Replaying the same sparse chains and bank in
[Clipper 6](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/clipper/clipper.cpp#L625-L682)
showed that the skipped edge between the last and first vertices of an
open path affects how the sweep starts. Correcting three votes changed
the horizontal counts from 25 and 37 to 28 and 34. The selected angle
changed from 17.419° to 8.710°. Studio's listing measures 9.000°.

The [guide clipper](../crates/slicer/src/bridge/expansion/guides.rs)
reverses an affected piece only when it can identify the whole clipped
run uniquely. Coincident or ambiguous runs keep their original order.
The extra clip applies only to the automatic vote. Construction still
uses the original finite segments. Neither the sparse paths nor their
printed directions are changed by this operation.

* The directed segment multisets agreed with Studio in 76 recorded
  and transformed cases. This check does not establish traversal order.
* Of 2,592 terminal horizontal cases, 1,952 had the same undirected
  segments in both clippers. Direction discrepancies on those fell
  from 630 to zero. The other 640 already differed in clip coordinates.
* Of 10,500 generated open paths, 10,213 had the same undirected
  geometry. Direction discrepancies there fell from 460 to 69.
  A separate set of 9,000 shelf and cropped-hole cases retained 1,978
  differences. Interior turns remain an open problem.

### Finding the nearest guide

On identical ordered inputs, 10 of 260 nearest-guide queries returned
a different segment from Studio. Two were on the cube, eight on the
holder. The [index](../crates/slicer/src/bridge/expansion/index.rs)
now truncates each midpoint toward zero and shares the
[median partition](../crates/slicer/src/geometry/median.rs) used by
seam placement. This preserves Studio's ordering of equal centroids.
The nearest segment can legitimately change when input order changes.
Both implementations agreed on the original queries and on all 1,040
queries including order and direction permutations.

The [Studio distance calculation](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Line.hpp#L43-L69)
compares squared distances in the local frame of the strand. In 6,048
queries on symmetric sloped segments, the original index differed 676
times. Matching the partition left 458 differences. Keeping the 10 nm
grid left 174. Using the local projection removed the rest. The Rust
fixtures include a tie and a sample one tick to either side, with
positive and negative half-integer midpoint keys.

### Sampling and voting at thresholds

The [sampler](../crates/slicer/src/bridge/expansion/votes.rs) mirrors
[Point.hpp](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Point.hpp#L534-L541).
Dividing 2.0 by the double-precision scale and truncating gives 199,999
ticks. An isolated edge at that length gives no samples. At exactly
2 mm it gives two. Normalize the edge in working units before applying
the single-precision advance. Swapping the operations shifted a sample
by 10 nm on a 4.620 by 11.088 mm diagonal, changing the majority from
three horizontal and four vertical votes to four and three.

The pinned C++ loop and Rust produced the same 46,434 sample locations
on 2,014 contours with the default compiler settings on this Mac.
Allowing fast fused multiply-add in the C++ test shifted 151 positions.
The direction window uses radians until the weighted mean is complete.
With two positive X guides, changing the third vector from
(200000, 64983) to (200000, 64984) in working units changes the sweep
from 96° to 90°. The projected sweeps matched the C++ loop in 23
boundary cases and 2,500 generated sets of weighted vectors.

The [expansion stage](../crates/slicer/src/bridge/expansion.rs) owns
this search. A forced angle bypasses it. Its version changed while the
typed inputs and projections stayed the same. The direction, sample
count and resulting regions remain inspectable. The geometric ranking
and shallow-crossing check use millidegrees. On cube layer 14 both
implementations voted for 6.923°. We retain 90° because no interior
guide spans a full pitch across that proposed direction. The second
seed inherits that choice after collision. This intentional difference
from Studio remains visible in the listing.

### Results on 45 parts

The same 41 parts and four previously unseen models used the same X1C
profiles. The new models were selected by input digest among eligible
mechanical parts before measuring the candidate. Their results were
unchanged in all builds. Gauge had 74.636 mm² of footprint disagreement
and 99.695% IoU. Bolt had incomplete contours, tester had a detached
island on layer 6 and track had five unsupported bridges.

**One new regression blocked the holder.** The initial build passed 28
of 45 cases. Correcting open-guide directions kept all 28. Correcting
nearest-guide selection left 27. The 17 earlier failures remained
blocked, including junction where the unsupported bridge count changed
from eleven to ten. The sampling and voting changes preserved all 27
listings byte for byte and all 18 warnings. The two
[Benchy listings](benchy-x1c.md#automatic-bridge-direction) were
byte-identical through all three changes.

On the 27 parts with comparable listings in every build, 24 files
were unchanged. The table shows all three changed parts. Angles are
length-weighted estimates from the dominant direction of bridge moves
longer than 1.5 mm. Layer numbers start at one. Bridge differences
measure the symmetric difference on that physical layer.

| Part and layer | Angle before → after | Studio | Bridge difference, mm² before → after | Whole part difference, mm² before → after |
| --- | ---: | ---: | ---: | ---: |
| Gear 94 | 17.420° → 8.710° | 9.000° | 35.339 → 15.923 | 348.266 → 331.972 |
| Cube 146 | 3.699° → 1.233° | 1.233° | 92.557 → 0.727 | 226.793 → 140.204 |
| Teardrop 124 | 54.000° → 55.385° | 55.386° | 64.023 → 0.552 | 82.460 → 20.014 |

Only the gear changed in the direction correction. Its whole-part
travel error grew from +334.523 to +366.226 mm, with five more
retractions. Its absolute layer travel error fell from 1,449.936 to
1,423.444 mm. The nearest-guide change accounts for the cube and
teardrop results. Teardrop was a holdout for the original comparison.

For these same 27 parts the overall footprint difference fell from
3,805.730 to 3,640.401 mm². The bridge difference fell from 1,957.437
to 1,782.720 mm². Each sum below takes absolute values at the indicated
granularity before adding across parts. There is more cancellation
within parts in the earlier build.

| Sum of absolute errors | By part, before → after | By layer, before → after |
| --- | ---: | ---: |
| Extruding path, mm | 1,518.778 → 1,541.178 | 3,190.586 → 3,170.030 |
| Filament, mm | 57.675 → 58.531 | 121.954 → 119.674 |
| Travel, mm | 5,220.434 → 5,242.393 | 20,849.720 → 20,813.485 |
| Retraction pairs | 460 → 465 | 1,048 → 1,047 |

The independent readers checked 2,973 physical layers per build for
the paired set. Deposits changed from 1,998,479 to 1,998,440, bridge
moves from 9,020 to 8,981 and retraction pairs from 21,971 to 21,976.
No accepted listing had a missed bridge contact. The holder is excluded
from both columns above. Its previous listing passed the readers.

### Holder contact regression

The old holder listing had 98.352 mm² of footprint disagreement.
The [landing check](../crates/slicer/src/validation/landings.rs) now
blocks the preview on layer 22 at Z 4.4 mm. One of 1,305 bridge moves
starts without contact. The centre at (148.624, 103.045) mm is 0.530 mm
from the nearest sparse strand. Their widths are 0.406 and 0.450 mm,
so even the outer edges miss by **0.102 mm**. The other end lands.

The provisional and printed sparse strands agree there. The failing
end belongs to required solid fill. The first sparse crossing in the
direction of the row is 5.154 mm away. Extending the other way reaches
the sparse centre after 0.564 mm but exits the assigned bridge region
after 0.022 mm. The [landing stage](../crates/slicer/src/bridge/anchoring.rs)
only trims optional extensions and retains required material. The
independent endpoint check remains strict.

The earlier direction was 65.677°. The corrected search gives 70°.
Studio's listing measures 67.498°. On the captured inputs the pinned
C++ search and vote also return 70°, with 67 samples and horizontal
counts of 5 and 40. Replaying the expansion and intersection with
Clipper 6 on the same deep-fill region gave the same vote both before
and after rounding the candidate to micrometres. The vote was also
unchanged on all four other captured seeds in these controls.

Changing the height of one endpoint by 10 nm can change which edge
closes a contour. Omitting that edge in the sensitivity test produced
67.5°. The captured edge is exactly horizontal even before projection.
There is no evidence for applying that perturbation. Resolving the
remaining difference requires a comparison of the earlier solid
surfaces and provisional sparse guides. The final printed infill is
insufficient to recover the provisional guides that Studio used.


### Additional holder controls

Replaying the pinned candidate calculation and the provisional sparse
guides independently left the 70° result unchanged on layer 22. So did
all 384 orders and reversals of the four captured sparse chains.
Rebuilding the earlier Classic edge before projection gave a slope of
the opposite sign to the perturbation that removes the deciding sample.
The 67.5° result remains unexplained. The holder stays blocked.

A sloped-edge control also rejected a proposed way to adjust sparse
guides. Moving just the row coordinate to Studio's grid without
recomputing the intersection with the edge added a spurious 1.4 µm
guide. The pinned clip and vote changed from 90° to 30°. Computing both
coordinates at the same precision retained 90°. The one-coordinate
adjustment was excluded.

## Fitted extrusion

The [row fit](../crates/slicer/src/fitted.rs) uses the spacing that
placed the rows, before the public width snaps to micrometres.
[Studio's flow adjustment](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Flow.cpp#L142-L177)
adds the spacing change to the original width. Its
[area calculation](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Flow.cpp#L217-L246)
uses the resulting width and layer height. The control below uses
the tagged C++ calculations for a 0.42 × 0.2 mm rounded line with
the actual local fitted pitch as input. It isolates flow from the
choice of raster and the number of rows.

| Span, mm | Pitch, µm | XY width, µm | Flow width, µm | Area, mm² |
| ---: | ---: | ---: | ---: | ---: |
| 8.000 | 380.95 | 424 | 423.87038 | 0.076190002 |
| 8.005 | 381.19 | 424 | 424.11038 | 0.076238006 |
| 8.012 | 381.52 | 425 | 424.44038 | 0.076304004 |

Three spans exercise both kinds of rounding disagreement. The first
two share a public width but carry different volumes. In the last row
rounding the flow width would give 424 µm, while rounding the pitch
first produces a 425 µm public width. At a fixed pitch, the extracted
arithmetic matched the C++ float bits on 16,682 controls. The regression
tests also cover reordered and split passes, reversed bridge chains,
skipped shell edges, and rejection of missing or extra fits.

The [bottom and internal solid drafts](../crates/slicer/src/solid/continuity.rs)
record fits only for nonempty passes. Their original pass IDs survive
turn assembly. Thin air bridges use the same flow calculation. A
non-unit bridge ratio still multiplies the area after fitting in our
implementation. Studio can also adjust the input geometry in that case.
The pinned comparison uses a unit bridge ratio. Round bridges keep
their existing cylindrical area. Ordinary lines, variable-width paths
and the geometric contact tests are unchanged.

### Material across the 45 parts

This is a repeat of the [same 45 parts](#results-on-45-parts).
The same 18 cases failed with the same diagnostics. Of the 27 accepted
listings, two remained byte-identical. All 27 preserved footprint
differences by feature, path lengths, travel and retractions.
Across 2,973 physical layers the overall footprint disagreement remains
3,640.401 mm². The separate bridge comparison measures 1,782.720 mm². Feature footprints overlap and cannot be summed.

| Sum of absolute filament errors, mm | Previous | Fitted pitch |
| --- | ---: | ---: |
| By part | 58.531 | 56.045 |
| By layer | 119.674 | 115.310 |
| By layer and feature | 217.258 | 212.762 |

The magnitude of the signed part error fell on 15 parts, rose on
10 and stayed the same on two. The gauge changed from −1.069 to
−0.877 mm. The [Benchy result](benchy-x1c.md#fitted-extrusion)
illustrates why part totals alone are a poor indicator of local flow.

## Bridge candidates and direction guides

The [internal bridge detector](../crates/slicer/src/bridge/candidates.rs)
uses the nominal solid line, bead shape and layer height to derive the
spacing `p` on Studio's 10 nm grid. For the 0.42 × 0.20 mm rounded
line this gives **377.07 µm**. The public pitch stays at 377 µm.
[Studio's candidate pass](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L2891-L2933)
gives walls and lower solids a three-pitch margin. A wholly unsupported
component qualifies regardless of area. For partial support the free
area must exceed `9p²`. Expand by four pitches and intersect with the
component. Add back remnants only for areas strictly between `p²`
and `12 mm × p`. Keep the working scale through closing and clipping.

Two threshold controls distinguish the area test from its inputs.

| Height, µm | Free rectangle 800 µm wide | After margin on the lower mask |
| ---: | --- | --- |
| 1,599 | Reject | Reject |
| 1,600 | Accept | Reject |
| 1,601 | Accept | Accept |

The lower mask is 3,062 µm wide and 2,262 µm taller than the listed
height. Compared with rounded spacing, each edge moves 0.21 µm farther
in. Tagged C++ and Rust agree on the threshold. In isolation, changing
only the threshold left the previous 45 parts and Benchy unchanged.
Using the same spacing for the offsets also changed the sample and
Benchy listings. A cache control varies the height 200 → 201 → 200 µm
on the same masks. The two settings have identical public pitch,
different decisions and a cache hit on undo. With internal detection
disabled that spacing drops out of the key.

### Closing the candidate

The first offset difference in five captured cases was the small
0.1 µm close. Replaying the larger pitch offsets with identical
inputs reproduced the reference. The two closes in the candidate
pass now preserve input order, use the preceding edge normal and
remove collinear points in the [miter operation](../crates/slicer/src/geometry/fine/offset.rs).
This change is local to bridge candidates. The shallow, unrotated bend
controls matched 432 of 432 times, up from 224. With rotation the
counts were 1,416 of 1,728 bends and 1,289 of 1,728 holes. Clipper2
cleanup can still disagree on intersections and contour openings.

On the rounded part at layer 124 the first close differs during
shrink, then converges at the three-pitch offset. The final close
and intersection add a point on a nearly horizontal edge in both
the tagged replay and our result. Both project to the same micrometre.
It changes where the open sampling walk starts and exposes 11.803 mm
of an edge. Six extra samples change the split from 12 to 24 votes
to 12 to 30. The constructed span mask stays the same. The measured
orientation changes from 30.000° to **38.571°**, matching Studio's
52 long strokes to within 0.001°. The whole part's footprint error
falls by 112.621 mm². The tagged replay has 23 native vertices and
our candidate has 24. Angle agreement does not imply equal contours.

The same isolated change increases disagreement by 0.282 mm² on
the gear. The 0° direction on layer 41 stays fixed. Two connecting
turns near X = 122.747 mm in Studio become travels here. We retained
the wall and landing checks.

### Voting on the sparse grid

**Direction guides** is a cached layer output for the automatic angle
on the next layer. It reads the object grid, provisional contours and
connected paths. Fixed angles and 0% or 100% infill have no such
node. Empty layers share an empty input. The [graph tests](../crates/slicer/tests/bridges.rs)
exercise resolution edits, fixed angles, density endpoints and undo.
The [guide walk](../crates/slicer/src/connect/sweep/lattice.rs)
recomputes both coordinates of intersections following
[Studio's scan](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp).
Changing just one coordinate can create a false 1.4 µm guide. The
sloped return and hole controls reproduce the five and fourteen
points from the tagged walk. Ambiguity or a different chain or turn
count falls back to the original guides with unique corners restored.
Equal counts cannot establish identical topology. Only the heading
uses the new walk. All anchor searches, clearance tests and emitted
paths still use the finite printable geometry.

On the cap at layer 146, the C++ scan reproduced all 241 points of
the preceding two guide chains and the clipper reproduced 219 directed
segments in order. Two 0.189 µm return edges affected three of 129
nearest-segment votes at shared endpoints. The angle changed from
17.743° to 17.283°. Tagged code on the same captured inputs gives
17.283° even when recomputing the preceding offsets. Studio's final
listing gives 26.187°. The original Studio masks and their opening
order remain unknown. Changing only the sampled hole's starting
vertex produced 22 headings in a sensitivity test. We retained the
source traversal and tie rule. The cap's footprint disagreement fell
5.029 mm² while its travel error rose 6.655 mm and it added one pair.
All 677 bridge moves passed the contact check.

## Solid loop openings

The [junction simplifier](../crates/slicer/src/solid/bands/junctions.rs)
checks long straight runs before the existing short-edge approximation.
[Studio's straight-run rule](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Arachne/utils/ExtrusionLine.cpp#L76-L128)
limits the accumulated area deviation, the distance of the current
point from the chord and the error in extruded area. On 5,162 forward
controls, Rust and tagged C++ made the same 12,455 removals. We keep
turnarounds where removing a point could erase a bead beyond the chord.
Our skeleton points are already projected to micrometres when the
test runs. The source operates on finer junctions. The short-edge
replacement and ordering of the first vertex also remain different.

[Studio centres the mesh](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L76-L95)
before [opening internal loops](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillConcentricInternal.cpp#L42-L87).
The [shell seam stage](../crates/slicer/src/solid/floating.rs)
now receives the local mesh centre on layers with ordinary closed
variable-width loops. The origin of the STL can be far from that point.
Changing placement on the plate does not change it. Floating loops
still depend on lower sparse support. Their
[supported interval search](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillFloatingConcentric.cpp#L540-L602)
now considers the repeated closing vertex when an interval wraps
around the ring. This resolves ten discrepancies in 208 synthetic
interval masks. Of the original 27 comparable parts only the screw
listing changed in this last step. Its absolute layer travel error
rose 4.205 mm. The Benchy listing was byte-identical in this step.

The table isolates each change in sequence on the same 27 parts and
the [same Benchy](benchy-x1c.md#bridge-candidates-direction-guides-and-solid-openings).
Travel columns sum absolute physical-layer errors, in mm. Each
footprint column is the symmetric difference in mm², summed over
the physical layers. All entries use Studio routing.

| Last change included | 27 parts, footprint | 27 parts, travel | Benchy footprint | Benchy travel |
| --- | ---: | ---: | ---: | ---: |
| Fitted extrusion | 3,640.401 | 20,813.485 | 82.041 | 957.613 |
| Native bridge spacing and offsets | 3,640.405 | 20,813.485 | 81.998 | 957.405 |
| Direction guides | 3,635.377 | 20,820.140 | 81.998 | 957.405 |
| Straight junctions | 3,636.131 | 20,777.794 | 82.068 | 1,009.431 |
| Candidate closing | 3,523.792 | 20,778.199 | 82.073 | 1,009.431 |
| Local mesh centre | 3,523.790 | 20,526.961 | 82.073 | 1,022.255 |
| Wrapped support intervals | 3,523.790 | 20,531.166 | 82.073 | 1,022.255 |

On Benchy layer 2, the two runs of 13 and 9 ordinary openings in our
output come from a single 12,779-vertex narrow contour. There are no
repeated vertices and the point-contact split also gives one part.
The tagged path sorter reproduces our order when it first orders 13
and then accumulates all 22. In isolation it gives Studio's order for
the nine. The listing alone cannot recover the source surfaces before
clipping. On layers 195, 198 and 199 the innermost openings seen in
Studio are present in our junction chains before simplification.
Those candidates disappear in simplification, upstream of the sorter.

### Results on 50 parts

We reused the preceding 45 listings and froze five unused part
families by digest before the new comparison. The same 45 baseline
results reproduced exactly. All 50 input digests are distinct.
The five new cases use the same presets, transform checks, reference
generator and two frozen binaries as the older cases. They become
regression cases after this comparison.

| New part | Physical layers | Footprint error, mm² before → after | Travel error, mm before → after | Pair error before → after |
| --- | ---: | ---: | ---: | ---: |
| Connector | 63 | 8.368 → 8.372 | −124.663 → −104.716 | −1 → −4 |
| Tube | 100 | 177.465 → 177.465 | +1,056.489 → +1,052.869 | −11 → −11 |

Fit failed the cantilever check on layer 46. Power had four unsupported
bridges before and seven after. Siren had seven in both runs. In the
previous set, junction changed from ten unsupported bridges to nine.
The [holder](#additional-holder-controls) still failed. Both builds
blocked the same 21 of 50 cases. Eight parts failed on unsupported
bridges, six on cantilevers, four on missing islands, two on detached
islands and one on incomplete contours. These parts have
no score. The totals below cover the other 29 parts, excluding Benchy.

| Error across 3,136 physical layers | Fitted extrusion | Current |
| --- | ---: | ---: |
| Overall footprint, mm² | 3,826.234 | 3,709.627 |
| Bridge footprint, mm² | 1,784.958 | 1,665.659 |
| Floating vertical shell footprint, mm² | 715.571 | 719.174 |
| Internal solid footprint, mm² | 569.584 | 571.354 |
| Absolute extrusion distance by layer, mm | 3,724.137 | 3,724.510 |
| Absolute extrusion distance by layer and feature, mm | 6,792.827 | 6,792.494 |
| Absolute filament by layer, mm | 125.192 | 125.191 |
| Absolute filament by layer and feature, mm | 224.053 | 224.050 |
| Absolute travel by layer, mm | 22,537.112 | 22,296.852 |
| Absolute retraction pairs by layer | 1,153 | 1,146 |

Footprint disagreement fell on eight parts, rose on sixteen and
stayed the same on five. The rounded part accounts for 112.621 mm²
of the 116.607 mm² net improvement. The largest increase was 0.450 mm²
on the cube. Per-part absolute retraction error rose from 477 to
482 pairs despite the lower layer total. On the connector, the
signed travel error shrank while three more retractions were missing.
These results do not establish uniform improvement.

The two independent readers checked 58 corpus listings and both
Benchy routing policies. The 29 current corpus listings contained
2,214,968 deposits and 23,588 retraction pairs. All 9,247 bridge
moves passed the contact test. Neither build produced a detached or
cantilever layer among the accepted cases. These are offline checks.

## Short solid segments

The [simplifier](../crates/slicer/src/solid/bands/junctions.rs)
used to drop a junction if either adjacent segment was short enough.
[Studio's rule](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Arachne/utils/ExtrusionLine.cpp#L96-L177)
is directional. After testing straight runs, measure the incoming
segment from the last retained junction. The
[resolution and deviation](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Arachne/WallToolPaths.hpp#L19-L21)
are converted to 10 nm units before squaring. The resolution
truncates to 49,999 ticks. The incoming distance must be smaller,
and the squared height of the area accumulated across consecutive
skips must fit the 25 µm limit. An outgoing distance of 1 mm already
exceeds twice that resolution. In this case Studio can replace a
pair of junctions at a fold by intersecting the adjacent lines.

We preserve turnarounds and the existing short-edge checks for
local distance and spacing variation. In one synthetic fold, Studio
replaces the two middle points of (−650, 0), (0, 0), (−300, 6),
(800, −4) µm with (360, 0) µm. Adding one more point at (1300, −4)
and translating the whole path 150 µm vertically changes a subsequent
removal in the C++ replay. We retain the deposited return. Coverage
against the clipped island, including holes, is still required.
Only the **Narrow strokes** version changes. Placement, speed and
machine settings remain downstream.

The tagged C++ caller and the Rust simplifier produced identical
ordered points and widths on 6,000 directed, bounded-slope paths,
176 area controls and seven captured loops in both directions. Of
11,886 paths representable on our grid, 11,500 matched. The first
differences were 316 reversals or points beyond the chord, 36 fold
replacements, 22 local distance checks, six spacing checks, four
repeated or coincident points and two explicit open paths with
coincident ends. Rust infers closure from the endpoints. Another
30 submicrometre controls ran only in C++. The committed fixtures
include a 0.2 mm segment followed by a 5 mm taper and its reverse,
the 499 and 500 µm and 999 and 1,000 µm boundaries, an accumulated
height failure, the fold and a width step.

On the [same 50 parts](#results-on-50-parts) the 21 blocked parts
reproduced the exact same diagnostics. Of the 29 accepted parts,
25 improved in footprint agreement, two stayed byte-identical and
two regressed. Torus added 0.074 mm² and teardrop added 0.008 mm².
Bridge, wall, skin, brim, gap and sparse footprint errors stayed
unchanged. The comparison below excludes Benchy.

| Error across 3,136 physical layers | Previous | Directional short segments |
| --- | ---: | ---: |
| Overall footprint, mm² | 3,709.627 | 3,646.458 |
| Floating vertical shell footprint, mm² | 719.174 | 519.517 |
| Internal solid footprint, mm² | 571.354 | 491.763 |
| Absolute extrusion distance by layer, mm | 3,724.510 | 3,718.408 |
| Absolute filament by layer, mm | 125.191 | 122.446 |
| Absolute travel by layer, mm | 22,296.852 | 22,288.234 |
| Absolute retraction pairs by layer | 1,146 | 1,140 |

Travel results vary. The wheel's absolute layer travel error fell
220.902 mm. The tube, cap and cube rose 58.980, 56.560 and 56.392 mm.
Absolute travel error summed by part rose from 6,293.343 to
6,391.923 mm. [Benchy](benchy-x1c.md#bridge-candidates-direction-guides-and-solid-openings)
improved on footprint and layer travel but worsened on total
extrusion and filament errors.

The independent readers checked 2,238,175 deposits and 23,562
retraction pairs on the 29 parts. None of their 9,247 bridge moves
missed contact. Both Benchy routes passed the same checks and had
identical deposits.

## Bridge sampling around holes

The [Studio vote](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3177-L3215)
walks the polygon edges in union order and skips the implicit closing
edge. At a flat minimum of a clockwise hole, Clipper2 opens one vertex
later than Studio's Clipper 6. The [opening rule](../crates/slicer/src/geometry.rs)
already used before simplifying mesh cuts now also runs on the local
vote contours in **Bridge areas**. It leaves the canonical masks,
external direction search and fixed angles alone. No new settings
or inter-layer reads are needed.

On identical projected vertices, the opening matched the pinned C++
union in 616 of 616 regular and notched holes, up from 192. Another
3,867 polygons included 4,512 holes with repeated minima. All 4,512
matched, up from 1,806. A [regression test](../crates/slicer/src/bridge/expansion.rs)
checks each rotation of a 6 × 8.5 mm hole, the outer ring and the
resulting 34 samples. This is a test of the opening given the same
vertices. It does not cover differences in earlier construction.

### Results on 55 parts

This pass adds five mechanical parts from unused families. The part
digests were fixed before testing the candidate. The same 50 prior
reference digests and baseline results reproduced exactly. Benchy
and 30 of the 32 comparable parts remained byte-identical. Both
builds blocked the same 23 parts. The five new results are below.

| Held-out part | Physical layers | Footprint error, mm² | Travel error, mm | Pair error |
| --- | ---: | ---: | ---: | ---: |
| Fixture | 110 | 118.770 | −208.174 | +2 |
| Housing | 55 | 6.802 | +85.148 | −2 |
| Splitter | 54 | 10.115 | +329.946 | −5 |
| Catch | Blocked | One unsupported bridge move | — | — |
| Hub | Blocked | Three missing islands on layer 1 | — | — |

Two accepted listings changed. Studio angles below are measured
from the long extruding moves. The C++ replay uses the same captured
intermediate geometry as the Rust test.

| Part and layer | Previous angle | New angle | C++ replay | Studio listing | Layer footprint disagreement in mm² |
| --- | ---: | ---: | ---: | ---: | ---: |
| Cube 136 | 135.000° | 135.714° | 135.714° | 135.713° | 68.660 → 3.669 |
| Slot 61 | 177.605° | 177.525° | 177.525° | 177.439° | 11.641 → 6.167 |

On the cube the layer below also changes because **Bridge rims**
consumes the next layer's footprint. Layer 135 falls from 3.672 to
0.370 mm². The slot gains and loses samples on two earlier layers
without changing the axes there. Its total signed extrusion distance
error grows from −2.660 to −2.669 mm.

Two rejected parts changed their unsupported move count. Both remain
blocked. Power on layer 16 goes from seven to four. The C++ replay
confirms 54.444° on our inputs, against 53.544° from the Studio
listing. During the earlier change from four to seven, the seed,
anchor bank and preceding deposits matched. Seven exact endpoint ties
changed nearest segments. Moving an unsupported end to the first
sparse crossing would remove required solid material. The trim
guard rejected it. The Studio reference itself has 18 distinct
uncovered endpoints on 28 of 433 bridge moves on this layer under
the same nominal bead contact test.

Junction goes from nine to ten. The new miss on layer 16 is 0.186 mm
from contact. The other nine are on layer 63. Restoring eight openings
matches all 36 contour starts and the pinned vote gives 8.697° on
our segments in their current order. The tagged clipper produces
the same 302 directed segments in a different order. Three exact
ties switch, yielding 9.023°. Replaying the preceding offsets as
well gives 9.338°. Studio's listing measures 10.539°. The guide
order and earlier candidate geometry remain unresolved.

| Error across 3,355 physical layers, excluding Benchy | Previous | Corrected openings |
| --- | ---: | ---: |
| Overall footprint, mm² | 3,782.144 | 3,708.378 |
| Bridge footprint, mm² | 1,981.593 | 1,915.909 |
| Floating vertical shell footprint, mm² | 680.505 | 672.886 |
| Sparse infill footprint, mm² | 1,248.425 | 1,234.930 |
| Absolute extrusion distance by layer, mm | 3,878.371 | 3,877.349 |
| Absolute filament by layer, mm | 143.845 | 143.848 |
| Absolute travel by layer, mm | 24,225.377 | 24,196.102 |
| Absolute retraction pairs by layer | 1,197 | 1,192 |

The independent readers verified all 64 accepted corpus listings
and both Benchy routes. The current 32 corpus listings have
2,288,971 deposits and 24,774 retraction pairs. All 10,017 bridge
moves passed the contact check. The 23 rejected parts include nine
with unsupported bridge moves, six with cantilevers, five with
missing islands, two with detached islands and one with incomplete
contours. They remain outside the distance and footprint totals.

## Sparse turns and narrow loop starts

These tests use the [same frozen profiles](#protocol) and Studio
02.09.02.62. We compared decisions on common inputs before comparing
listings. A source replay establishes what Studio would do with those
inputs. Its listing alone cannot tell us every intermediate polygon.

### Which sparse boundary is safe to use

[Vertical shell](../crates/slicer/src/shell.rs) retains the Classic
interior and the accepted shell stencil in 10 nm units. It still filters
small components on the object grid. If the skin classifier removes
islands, a subset can recover detail only when the complete component
and its holes project uniquely to the remaining mask. A missing hole
or partial island prevents that replay. A 0.4 µm slit that disappears
during projection exercises this distinction.

The second minimum-area pass may also promote a whole pocket after
the shell cut. On layers without exposed top material, the input
and output of **Expand surfaces** identify that promotion. The
[component check](../crates/slicer/src/geometry/fine.rs) selects
the remaining islands before the safety offset. The promoted pieces
join the preceding solid intersection as in [LayerRegion](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/LayerRegion.cpp#L897-L913).
Subtracting the survivors from the domain to reconstruct that solid
introduced an extra near-backtracking vertex in a C++ control. Any
later mask change falls back to the actual clipped mask.

The [sparse contour stage](../crates/slicer/src/connect.rs) subtracts
the stencil from the interior. For our single-extruder rectilinear
pair, [Studio sorts groups by spacing](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L93-L105).
When the solid group comes first, its intersection with the interior
also cuts the sparse group with the [0.1 µm safety offset](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L458-L471).
This only covers the identifiable shell cut. Other, more general
combinations of previous fills still use their resulting masks.
The wall overlap, bridge rim and printed-wall clearance are separate.

A taper test changes the sparse width across the solid width. The
priority changes and the neighbouring shell projections stay cached.
Changing the link limit or turning wall fitting off reuses the same
contours. Undo restores the previous walk with no stage computations.
Slices shows the selected boundary, priority and grid in **Sparse
contours** and **Sparse walk**. Routing and placement still operate
on complete chains downstream.

### Selecting and projecting a turn

The [native walk](../crates/slicer/src/connect/sweep/lattice.rs)
recovers the signed row index from the clips. The intersection uses
the mesh centre restored on the section grid. The projected path uses
the same transverse origin as its clips. The two miter offsets use the
[existing Clipper 6 corner rule](../crates/slicer/src/geometry/fine/offset.rs).
The [tagged walker](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L1576-L1583)
sums in contour winding order and prefers the previous column on
an exact tie. Intersections on one straight edge can still have
unequal lengths after rounding to 10 nm.

We checked 48 synthetic variations of the source walk and retained
these [small regression fixtures](../crates/slicer/src/connect/sweep/lattice.rs).

* On a sloping bank beside a hole, rises of 4,998, 5,000 and 5,002
  ticks over 500,000 select next, previous and previous. At 5,080,
  projecting first breaks a genuine tie.
* On a pentagon with a hole, changing the first corner by three ticks
  changes a tie to a shorter next link. The direct offset produced
  chains of 10 and 4 vertices. The port and the tagged code both
  produce 12 and 2 in the tested orientation.
* Moving a notch one tick relative to the free-end inset switches a
  straight stroke to a six-point return. The tests straddle a half-µm
  centre and include negative coordinates and a translated part.
* Two inner hits at ±10 ticks collapse to one projected point.
  The two return ranges share that point, so a failed clearance test
  can restore both pairs of free ends together.

Each projected free stroke must fit in one original clip interval.
If projection loses a chain, invalidates a turn or crosses a missing
interval, we retry on the object grid. Dense 100% fill has its own
adjusted pitch. Explicit link limits and separate strokes retain
their existing paths. We kept our additional three-pitch limit above
80% density. In the pinned [make_fills](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L797-L871)
the new filler's spacing is initially zero when the limit is computed.
This is an intentional local guard. The 15% comparison never reaches it.

### Why the first junction matters

The [skeleton traversal](../crates/slicer/src/solid/bands/skeleton.rs)
uses the terminal quadrilateral of the last segment cell first when an
even inset reaches its rib. Odd centre strokes cannot start on that
boundary. Point sites and stitched segments cannot claim that position.
This implements the relevant part of [Studio's traversal](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Arachne/SkeletalTrapezoidation.cpp#L1982-L2013).
The first point survives simplification, which changes the openings
offered to the router. A C++ control using the original rib and quad
walk agreed across 26 cyclic rotations of six convex fixtures. It does
not establish full equivalence for nonconvex stitching.

[Junctions](../crates/slicer/src/solid/bands/junctions.rs) round the
Voronoi vertex, truncate the projected foot and interpolate from the
higher radius using [signed integer division](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Arachne/SkeletalTrapezoidation.cpp#L1832-L1848).
The arithmetic agreed in 5,012 C++ comparisons. The input positions
and radii are still estimates. On a near-level bisector the code keeps
the original projection if the new one would leave the surrounding
µm cell. The existing material and span checks remain in force.

A 2.4 × 8 mm strip illustrates the remaining precision issue. Moving
the two left corners in opposite directions by 0.05 µm leaves the
same rounded outline. The pinned beading code changes the two widths
by four ticks relative to one another and keeps a different rib.
Equalizing the widths removes the rib again. This demonstrates a
possible cause for a different loop opening without proving that
a particular hidden Studio contour had such a taper.

### Independent changes and the first 60 parts

This table shows successive builds of the offline comparison, all
against the same 240-layer reference. Each row adds one change.
The last column counts absolute travel distance errors separately
on every layer. This prevents cancellation between layers.

| Added change | Overall difference, mm² | Sparse difference, mm² | Travel error, mm | Absolute travel by layer, mm |
| --- | ---: | ---: | ---: | ---: |
| Previous build | 74.767 | 17.260 | +16.621 | 1,005.908 |
| Native row intersections and link decisions | 74.751 | 17.228 | +16.631 | 1,005.909 |
| Classic interior through the shell cut | 77.878 | 21.509 | +5.845 | 1,000.461 |
| First eligible rib | 77.812 | 21.509 | +60.017 | 961.666 |
| Mesh centre in section units | 81.017 | 24.777 | +66.188 | 970.597 |
| Integer junctions | 81.004 | 24.777 | +14.583 | 952.750 |
| Clipper 6 miter offsets | 72.860 | 13.708 | +18.815 | 935.606 |
| Retained shell and solid priority | 69.422 | 9.145 | +19.680 | 933.693 |
| Common transverse projection for the whole turn | 69.396 | 9.055 | +19.680 | 933.693 |
| Preserve surviving pockets | 67.651 | 6.525 | +13.033 | 940.340 |

The first 60-part run used the common transverse projection, before
the last row. The previous binary starts with SHA-256 `80fd8d5b2f73`
and the new one with `3497a80db037`. All 55 prior references and
baseline results reproduced. The five new inputs were frozen in
manifest `b2c8f494d3c8` before comparison. Both builds admitted the
same 33 parts and blocked 27. The 68 accepted listings including
both Benchy policies passed the independent island, contact and
retraction checks.

Across 3,380 physical layers outside Benchy, footprint disagreement
fell from 3,719.371 to 3,678.396 mm². It decreased on 24 parts,
increased on six and stayed unchanged on three. The two largest
reductions came from the cube and latch. The gear grew by 3.122 mm²
and the gauge by 0.670 mm². Total absolute layer travel fell from
24,233.204 to 24,224.588 mm, while absolute pair error increased
from 1,195 to 1,197. The wheel alone gained 184.282 mm of absolute
layer travel error. This prompted the sibling-order check below.

### Sibling order after stitching

The wheel's layer 34 explains most of the travel regression in the
60-part trial. A 1 µm mismatch between two ends made an inner loop
start as an open chain. Our exact-endpoint traversal processes open
fragments before closed cycles. After stitching closed the gap, the
inner loop still preceded the outer one in two insets. Comparing the
22 individual paths showed the same points, widths, starts and
directions before and after restoring their input order. The tagged
unanchored sorter reversed the entire sequence when given those two
exchanges.

[The narrow stroke stage](../crates/slicer/src/solid/bands/junctions.rs)
now retains the first quadrilateral's visit rank after stitching.
Only adjacent ranked, closed, even loops within an inset of the same
island can exchange places. Unranked paths and open arms are barriers.
A synthetic annulus exercises both cases. This changes neither the
endpoint tolerance nor the downstream route search.

| Wheel layer 34 | Incoming travel, mm | Retraction pairs |
| --- | ---: | ---: |
| Previous build | 575.547 | 44 |
| Integer interpolation and open fragments first | 778.993 | 53 |
| Restore visit order after stitching | 575.544 | 44 |

On the entire wheel, absolute layer travel error went from 792.045
through 976.327 to 762.287 mm. The overall footprint error rose by
0.132 mm² from the previous build. Restoring sibling order left the
Benchy listing with Studio routing byte-identical.

### Results on 65 parts

We compared the previous build (`80fd8d5b2f73`) with the final build
(`8cb9781202b1`). These are binary SHA-256 prefixes. All 60 prior
Studio references and baseline measurements reproduced. We froze
five more inputs and generated their references before testing the
candidate. The SHA-256 prefix of this last manifest is `09a041706d7d`.
The two latest batches are below. Their results are included in the
totals. None of the rejected cases contributed distances or areas.

| Input | Layers or first failed check | Footprint error, mm² | Travel error, mm | Pair error |
| --- | --- | ---: | ---: | ---: |
| Hook | 25 | 10.916 | +30.706 | +1 |
| Baseplate | Four unsupported bridge moves | — | — | — |
| Gasket | Cantilever on layer 26 | — | — | — |
| Rail | Missing island on layer 65 | — | — | — |
| Shim | Missing island on layer 1 | — | — | — |
| Shell | 35 | 240.850 | +1,066.950 | −6 |
| Axle tool | Cantilever on layer 15 | — | — | — |
| Clip | Unbalanced shell, 36 occurrences | — | — | — |
| Cover | 456 unsupported bridge moves | — | — | — |
| Frame | Incomplete contours | — | — | — |

Both builds admitted 34 parts with 3,415 physical layers. Area
disagreement fell on 25, grew on six and stayed unchanged on three.
The six increases were the gear, gauge, wheel, splitter, clamp and
fitting. The 31 blocked parts comprise 11 with unsupported bridges,
eight with cantilevers, seven with missing islands, two with detached
islands, two with incomplete contours and one with an unbalanced shell.

| Absolute error across accepted parts | Previous | Final |
| --- | ---: | ---: |
| Overall footprint, mm² | 3,961.465 | 3,917.969 |
| Sparse infill footprint, mm² | 1,345.527 | 1,269.627 |
| Bridge footprint, mm² | 2,097.857 | 2,101.446 |
| Floating vertical shell footprint, mm² | 739.626 | 739.458 |
| Internal solid footprint, mm² | 789.897 | 788.390 |
| Extruding path by layer, mm | 4,186.293 | 4,160.453 |
| Filament by layer, mm | 157.355 | 156.481 |
| Travel by layer, mm | 25,529.368 | 25,380.132 |
| Retraction pairs by layer | 1,253 | 1,247 |

Measuring against the total on each part also matters. Summing
absolute whole-part travel errors gives 8,040.910 → 8,070.312 mm
and the corresponding retraction counts give 493 → 501. Whole-part
travel worsened on 17 of 34 parts. The largest two footprint gains
came from the cube and latch, accounting for 36.624 mm² together.
Only two of ten new parts reached a listing. The wider experiment
exposes limitations in geometry coverage and does not establish
general parity.

The independent readers checked all 68 accepted corpus listings
plus both Benchy policies. The 34 current corpus listings contain
2,345,053 deposits and 25,342 retraction pairs. All 10,446 bridge
moves passed the contact check. No accepted listing had a detached
island or a cantilever layer.

### Why some measurements got worse

**Shell.** Total travel grew by 42.631 mm. Layer 34 accounts for
39.119 mm of that increase. Three left loop openings now match
Studio to within 1 µm on each axis. The first shifted from near
Y = 135 to 116.489 mm. Travel into, through and out of the three
loops is now 62.027 mm against Studio's 61.068. The earlier opening
hid excess travel elsewhere. The bottom and right groups alone
contribute +51.950 and +41.166 mm on the same layer.

**Gear.** Both builds selected 1,347 sparse turns. The number
rejected by fitting and clearance rose from 85 to 86. On layer 52
the same 13 links form two preliminary chains. With the new
projection two 1 µm endpoint changes extend the fitted intervals
from 14–27 and 37–50 to 13–27 and 37–51. Studio's C++ arc fitter
chooses those same spans on the rounded inputs. The two new arcs
clear the wall centre by 322.668 and 319.975 µm. The straight
fallbacks reach 333.872 and 333.077 µm against a required 334 µm.
Both turns split. On layer 57 a fallback changed from 334.510 to
333.517 µm. Layer 51 crossed in the other direction. The final gear
footprint error grew by 3.119 mm². We kept the clearance check.
The replay does not reveal Studio's unrounded input to arc fitting.

**Cap.** The bridge area error grew by 4.508 mm², entirely on
layer 146. The direction moved from 17.283° to 16.757°. Studio's
listing measures 26.187°. The tagged walker, clipping and voting
on our insets reproduce 16.757°. Omitting the earlier solid group's
0.1 µm offset on the same layer 145 shell gives 17.241°. Applying
it changes two shared-endpoint ties, increasing the votes in the
winning window from 71 to 73 of 129. Replacing the offset operations
in the replay with the tagged ones gives 15.739° on the same mask.
The voting input still differs upstream. Both listings here have
two bridge chains, with no turn split or landing adjustment. We
kept the solid priority rule and the separate contact check.

**Junction.** The part was already blocked. The count of unsupported
bridge moves rose from ten to eleven. Nine on layer 63 are unchanged.
A 40 nm change in the layer 15 sparse grid origin shifted the next
direction vote from 8.697° to 9.095° and exposed a second failed
landing on layer 16. The later miter change moved the angle to
13.343° with the same count. Both final endpoints also miss the
Studio deposits in the corresponding frame, by 114 and 251 µm.
Removing a failed end would discard required fill. The contact
check still blocks the listing.

A [six-vertex hole](../crates/slicer/src/geometry/fine/offset.rs)
reproduces a separate difference in cleaning the first inset.
Clipper 6 keeps (−1763, 1016) in 10 nm units. Clipper2 keeps
(−1759, 1023), leaving a 14 nm edge after the second inset.
Removing a near-straight vertex makes both stages agree in the
90° control. In a diagnostic replay on the junction, changing just
that corner preserved 305 undirected guide pieces but flipped 44
of 306 sampled directions. This is a reason to compare Boolean
cleanup and directed clipping separately. No global short-edge
filter or bridge-angle correction was added.

## Arc fitting and bridge guide order

The [Benchy experiment](benchy-x1c.md#wall-and-sparse-fitting-on-the-section-grid)
uses the same 240 layers and the same Studio 02.09.02.62 listing,
SHA-256 prefix `f52c732f35d6`. The previous binary reproduced its
recorded comparison exactly. We froze the new five-part set before
testing the changes. The implementation uses no reference paths.

### Where rounding changes the fit

Studio's [ArcFitter](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ArcFitter.cpp#L9-L93)
extends a circular fit on the original samples before simplifying
straight portions. [Circle.cpp](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Circle.cpp#L15-L188)
uses integer midpoint division, stores the centre rounded to the
nearest tick with ties to even, and truncates perpendicular points.
Its [endpoint tolerance](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Circle.hpp)
is 0.000005 of the segment length. The order and signed coordinate
frame of these operations matter.

* On a 1.04 mm span with 12 µm resolution, changing the middle
  height from 47.88 to 47.89 µm rejects a fit. The two paths are
  identical on the object grid. The [arc tests](../crates/slicer/src/classic/arcs.rs)
  also include a centre computed just above a half tick. Translating
  the determinant calculation to the first point changes which way
  the centre rounds.
* On a 1.6 mm return at 40 µm resolution, [two heights](../crates/slicer/src/connect/fit.rs)
  of 158.45 and 158.46 µm have identical projected paths and different
  fits. Moving the mesh origin along the rows also changes a fit,
  even though the row phase is unchanged. Only the active fit needs
  both coordinates. Moving an object on the plate changes neither.
* We replayed the tagged methods with floating point contraction
  disabled. The Rust and C++ arc indices, stored centres and sweeps
  to the nearest microradian matched across 5,204 synthetic inputs.
  Projecting first changed the fitted spans on 224. The same replay
  agreed on 6,564 arcs in 4,357 captured Benchy wall intervals and
  260 arcs in 46 sparse fits and retries from the gear. Eleven gear
  comparisons had a one-tick centre error before matching the source
  determinant calculation. A separate C++ build with contraction
  enabled changed one centre. These are checks on identical inputs.
  They do not prove that the installed Studio produced all the same
  inputs or that the final straight moves coincide with its arcs.

[Classic walls](../crates/slicer/src/classic/detail.rs) store two
signed bytes per matched vertex, plus the per-loop vector. A full
cyclic match has to preserve all vertices and winding, including
the scan start used to index support transitions. A collapsed
corner, changed topology or ambiguous source falls back to the
projected contour. The raw wall path remains a separate input for
support, seams and inspection. The [wall resolution stage](../crates/slicer/src/resolution.rs)
uses the fractions and mesh origin when identifying arcs, then
authorizes chords only on the printable paths. Slices and the
offline comparison show how many loops used section samples.

[Sparse walk](../crates/slicer/src/connect/sweep/lattice.rs) retains
the original crossings, anchors and return ranges alongside their
projected indices. The fit translates the arc back to the clipping
frame and checks the printed chords, occupied area, wall distance
and crossings. A veto splits the original walk and refits with
restored anchors. Turns sharing one projected point still split
together. The existing per-layer keys include the retained samples.
Sparse routing, placement, machine policy and G-code consume the
resulting ordinary paths.

### Four returns at a port

The two wall footprints improved on Benchy. Four previously
accepted returns now violate the **334 µm** centreline clearance
for these beads. The minima occur between a vertex of the new
printed inner wall and the interior of a sparse segment. The table
compares the same former sparse return against the two wall versions.
The last column instead compares Studio's own return and wall,
using the start radius and relative IJ centre for circular moves.

| Layer | Previous wall, µm | New wall, µm | Studio pair, µm |
| ---: | ---: | ---: | ---: |
| 29 | 340.813 | 333.455 | 309.276 |
| 30 | 338.905 | 333.330 | 327.589 |
| 35 | 339.358 | 333.825 | 333.761 |
| 37 | 338.713 | 333.825 | 333.680 |

Changing which endpoint defines the radius can shift Studio's
minimum by nearly 1 µm, enough to affect the last two decisions.
Our own printed moves are unambiguous. The new fitted arcs and
the straight fallbacks both fail. The four vetoes remove 19.460 mm
of extrusion after free ends are restored. We kept the clearance,
the two-way chord deviation bound and the contact checks. Across the
other 37 accepted models, turn vetoes fell from 192 to 156, including
40 to 12 on the latch and 86 to 77 on the gear.

### Floating arms and guide fragments

The [floating stroke order](../crates/slicer/src/solid/bands/ordering.rs)
starts at the first contributing site of eligible open centre beads,
following [Studio's floating fill](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillFloatingConcentric.cpp#L806-L869).
Only consecutive ranked arms at the same depth in one island can
exchange places. A shared site keeps its stable order. This does
not reconstruct every individual quadrilateral within that site.
The pinched-strip test checks the first arm, rotation of the input
ring and the ordering of ordinary concentric paths. On Benchy layer
38 the tagged sorter reproduced the wrong sequence given the old
inputs. Restoring the visit order recovered Studio's remaining group
sequence with unchanged individual strokes. One 0.53 mm arm still
runs in the opposite direction.

The [bridge guide clip](../crates/slicer/src/bridge/expansion/guides.rs)
now carries the surviving side of a joined output record to an
unambiguous terminal edge that was still active at the join.
Joined pieces are visited together in the earlier record's slot.
Both rules come from [Clipper 6](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/clipper/clipper.cpp#L1967-L1987).
They affect the automatic heading vote. Construction still uses its
original intersection segments. A reversal or permutation cannot
add material across a gap.

Of 62,384 deterministic synthetic inputs, 12,260 additional sequences
matched the tagged output exactly. The undirected segment multiset
remained unchanged. On 21 captured inputs the three reversed segments
were corrected and the number of segments in different positions
fell from 934 to 97. None of those 21 votes changed. Among 308
permutations and isolated chains, six direction mismatches remain,
down from 18. Equal-height event order, ambiguous joins and rounded
intersections remain sources of disagreement.

On the shell, we held the input segments and sampled boundary fixed
and varied the two guide operations independently. Joining fragments
reduced the number of uninterrupted runs from 23 to 12. It changed
12 exact ties at shared endpoints. All 82 nearest segment choices
then matched the tagged replay, although 12 positions in the full
sequence still differed. The winning direction went from 38 to 43
votes out of 82. A strict majority bypassed the fallback that had
selected 54.249°. Carrying the side alone had no effect here.
Both listings now have 13 bridge strokes longer than 5 mm on layer 5
and no bridge on layer 6. The long strokes measure 0.021° here and
0.001° in Studio. The listing cannot tell us Studio's original masks.

### Results on 70 parts

We reproduced all 65 earlier references and baseline measurements
with binary `8cb9781202b1`. We froze five further holdouts in manifest
`e7038bc1180a` and compared against binary `2de40cc1d285` using the
same options. All three identifiers are SHA-256 prefixes. The two
rightmost columns show signed differences from Studio for the new
build. Both builds stopped at the same check on rejected parts.

| New holdout | Layers or first failed check | Previous footprint error, mm² | New error, mm² | Travel, mm | Pairs |
| --- | --- | ---: | ---: | ---: | ---: |
| Button | 25 | 3.454 | 3.401 | +19.661 | +8 |
| O-ring | 25 | 23.151 | 21.477 | +57.800 | 0 |
| Screw tolerance | 15 | 34.967 | 33.838 | −328.037 | 0 |
| Light mount | Two missing islands on layer 1 | — | — | — | — |
| Pulley | Two cantilevers on layer 120 | — | — | — | — |

Both builds produced listings for the same **37 parts** with 3,480
physical layers. The other 33 include 11 with unsupported bridges,
nine with cantilevers, eight with missing islands, two with detached
islands, two with incomplete contours and one with an unbalanced
shell. The totals exclude these 33 cases and Benchy. Feature areas
can overlap and do not sum to the overall footprint.

| Absolute error across accepted parts | Previous | New |
| --- | ---: | ---: |
| Overall footprint, mm² | 3,979.541 | 3,711.167 |
| Outer wall footprint, mm² | 1,173.900 | 1,111.903 |
| Inner wall footprint, mm² | 1,311.998 | 1,181.567 |
| Sparse infill footprint, mm² | 1,298.236 | 1,165.698 |
| Bridge footprint, mm² | 2,109.413 | 1,933.829 |
| Floating vertical shell footprint, mm² | 747.093 | 739.026 |
| Internal solid footprint, mm² | 798.831 | 740.185 |
| Bottom surface footprint, mm² | 47.637 | 49.310 |
| Overhang wall footprint, mm² | 209.518 | 210.234 |
| Gap infill footprint, mm² | 445.22377 | 445.22390 |
| Extruding path by layer, mm | 4,193.314 | 3,845.534 |
| Filament by layer, mm | 157.441 | 141.590 |
| Travel by layer, mm | 26,139.173 | 23,158.069 |
| Retraction pairs by layer | 1,283 | 1,138 |

Footprint error fell on 31 parts and rose on four. The increases
were 0.0818 mm² on the pin, 0.0111 on the clamp, 0.0077 on the
countersink and 0.0024 on the fixture. The teardrop and fitting were
unchanged. Summing absolute errors in whole-part totals gives
2,264.828 → 2,047.644 mm of extruding path, 76.137 → 63.790 mm
of filament, 8,542.875 → 7,391.128 mm of travel and 513 → 480
retraction pairs. Whole-part filament error increased on 18 parts.

Two parts account for much of the gain. The shell contributed
158.187 mm² of the overall footprint improvement. Changing only
the guide order in the final build reduced its bridge disagreement
from 181.089 to 5.505 mm². On the cap, fitting the walls increased
absolute travel error by layer from 3,868.477 to 3,914.928 mm.
Changing the floating stroke order then reduced it to 1,514.876 mm.
The whole cap's excess retraction count rose from eight to 16.
The gear gained 12.401 mm² of footprint agreement while its absolute
travel error by layer grew by 33.439 mm.

Independent readers checked all 74 accepted corpus listings and
both Benchy policies. The 37 new corpus listings had 2,421,686
deposits, 26,327 retraction pairs and 11,393 bridge moves. Every
bridge move passed the contact check. No accepted listing had
a detached island or a cantilever layer.

## Solid grouping after bridge cuts

We compared the [Benchy listings](benchy-x1c.md#solid-grouping-after-bridge-cuts)
with the previous binary and replayed three upstream operations on
the same input polygons. They run in [Internal solids](../crates/slicer/src/solid/grouping.rs)
before the narrow test.

1. [LayerRegion](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/LayerRegion.cpp#L748-L758)
   subtracts expanded air bridges from the receiving solid.
2. [PrintObject](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3627-L3688)
   adds the supporting rim for spans above, cuts internal bridges and
   expands the union by 0.1 µm on affected layers.
3. [Fill](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L458-L471)
   gives bridge groups priority. It offsets the earlier groups by
   0.1 µm before taking their area out of solid fill.

Air contours retain their 10 nm coordinates. The solid source, internal
spans and supporting rim start on the object grid. The bridge coverage
audit still measures the unpadded partition. Only the grouping path
consumes the extra precision. A 10 nm edit to an air edge changes its
layer's classification while the empty layer, sweep reversal and undo
reuse cached results. Slices shows the grid and margin on affected layers.
The geometry checks, bridge history and path sorter are unchanged.

### Two groups on layer 2

The previous object-grid subtraction gave a 12,779-vertex contour
whose long sloping edge crosses a short vertical edge. That connection
put 13 and nine strokes in one ordered collection. Subtracting the air
masks before projection separates the two groups. Studio's Clipper
6.2.9 on those same masks gave 39 contours on the first cut and our
kernel gave 40. After the margin, both yielded six contours with
185.473857 and 185.473860 mm² respectively. Our result has three
fewer vertices. A 3 µm incline over 10 mm reproduces the split on
a simple shape. Another fixture checks that a hole in the cutter
leaves material and a span can cut through a rim.

The layer's travel error still grew from +64.040 to +65.093 mm.
Both builds finish on the same bridge. The first transfer of layer 3
then travels 15.565 mm against Studio's 47.568 mm, accounting for
32.003 of the 32.036 mm shortfall. In a separate endpoint replay the
tagged sorter recovers Studio's group sequence only after accounting
for two further input differences. Our layer has a 0.305 mm solid
stroke at a taper and Studio has a separate 0.546 mm bridge fragment.
Those endpoint comparisons are diagnostics. We retained the actual
strokes in the measured listings.

The [taper fixture](../crates/slicer/src/solid/bands/tests.rs)
narrows from 130 to 70 µm when the wall allowance is clipped away.
One centreline becomes two. Both short arms on the real part pass
the minimum thickness test. The tagged rectilinear walk using our
air mask also keeps one bridge chain at the discrepant row. The
exact Studio mask upstream of that walk remains unknown.

On layer 187 there is no bridge cut in the current layer. The union
of the solid and the new supporting rim covers 62.122681 mm².
Both kernels expand this to 62.134549 mm² with 201 vertices. Five
vertices differ by at most 20 nm. All 201 positions agree when
rounded to the object grid. This accounts for a change in floating
stroke generation unconnected to the air cut on layer 2.

### Clearance and kernel controls

The [four missing returns](#four-returns-at-a-port) also fail before
the fitted arcs are sampled into straight moves. Using unrounded
radii from the tagged fitter on the captured points gives circle
separations of 309.110, 327.616, 333.043 and 333.012 µm on layers
29, 30, 35 and 37. All four raw native walks clear 334 µm against
the original wall polygons. They fail against the fitted, printed
walls. On layer 30 the pinned offsets and walk reproduce all three
raw chains point for point. These checks support keeping the splits.

The six-vertex offset example described above first differs during
positive union of an eight-point path. The two kernels agree on
all eight points. [Clipper 6](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/clipper/clipper.cpp#L2845-L2855)
orders active edges by their rounded projections in this tie.
Clipper2 uses the sign of a cross product. In an isolated dependency
trial, matching just the reciprocal projection tie for closed edges
in miter cleanup recovered 7,260 of 7,260 first insets and 7,240 of
7,260 second insets on perturbations of that family. The installed
library has no per-operation hook for the comparison. Production
keeps the existing kernel. No global ordering change was made.

### Holes in a rotated bridge

[FillRectilinear](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L454-L490)
rotates a polygon along with its list of holes. When computing an inset,
[ClipperUtils](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ClipperUtils.cpp#L437-L490)
expands the holes separately, even if a rounded triangle has changed
winding. Our [bridge rotation](../crates/slicer/src/geometry/fine.rs)
keeps track of the clockwise holes through projection. A sign flip
is corrected only when positive union preserves every resulting ring
exactly. A collapse or a crossing uses the original projection. This
is local to **Bridge rows** on the fine grid. The projected object-grid
fallback and the other clipping operations have not changed.

In 10 nm units the triangle (0, 0), (5, 1000), (1, 170) has signed
area −75. At 45° rounding changes this to +68. With a 400 µm pitch,
the earlier walk lost both crossings at the first and second insets.
On the row Y = 300 the inner cut now excludes X = −28094 to 28724.
The two full contours match the tagged replay here, on a one-tick
perturbation of the triangle and on the no-hole control. Separate
tests exercise the collapse and crossing fallbacks.

The captured air mask at 148.390° on Benchy layer 2 contains no such
hole. The tagged walk on that input also produces one chain. Including
the earlier bridge masks changes the pitch by 10 nm and still gives
one chain. The endpoints of the missing fragment are close to
competing anchor expansions upstream. Replaying that partition on
our rounded inputs has not recovered Studio's exact mask.

### Results on 75 parts

All 70 earlier reference hashes and baseline measurements reproduced.
We compared `2de40cc1d285` with `6c152b9ef2b5`. The five new inputs
were frozen in manifest `6242ee36a25e` with Studio references before
the new comparison. These identifiers are SHA-256 prefixes.

| New holdout | Layers or first failed check | Footprint error, mm² | Travel error, mm | Pair error |
| --- | --- | ---: | ---: | ---: |
| Taper | 55 | 1.188 | +211.091 | +8 |
| Thin rim | 70 | 165.368 | +81.240 | +5 |
| Upright panel | 165 | 90.982 | +85.280 | −5 |
| Recessed strip | Ten unsupported bridge moves | — | — | — |
| Sloped body | Missing island on layer 143 | — | — | — |

The three accepted holdouts were byte-identical across builds.
Both builds admitted the same **40 parts** with 3,770 physical layers.
The other 35 hit the same checks, with 12 unsupported bridges, nine
cantilevers, nine missing islands, two detached islands, two incomplete
contours and one unbalanced shell. The totals exclude Benchy and the
35 rejected parts.

| Absolute error across accepted parts | Previous | New |
| --- | ---: | ---: |
| Overall footprint, mm² | 3,968.705 | 3,966.519 |
| Floating vertical shell footprint, mm² | 741.745 | 734.782 |
| Internal solid footprint, mm² | 746.891 | 746.729 |
| Bridge footprint, mm² | 2,019.758 | 2,019.758 |
| Extruding path by layer, mm | 3,899.264 | 3,894.273 |
| Filament by layer, mm | 144.620 | 144.537 |
| Travel by layer, mm | 23,907.884 | 23,891.197 |
| Retraction pairs by layer | 1,170 | 1,170 |

Seven footprints improved, 30 listings were unchanged and the
bracket, fitting and teardrop each worsened by less than 0.001 mm².
The screw accounts for 2.130 mm² of the 2.186 mm² improvement.
On layer 357 alone its disagreement fell from 2.362 to 0.234 mm².
The screw's total travel error grew in magnitude from −22.122 to
−48.050 mm. Summing absolute errors in whole-part travel across the
40 parts gives 7,768.739 → 7,790.557 mm. Whole-part extrusion error
fell from 2,096.495 to 2,093.392 mm and filament error from 66.422
to 66.336 mm. Retraction counts stayed unchanged on every part.

The independent readers verified all 80 accepted listings from both
builds plus both Benchy policies. The 40 current listings have
2,478,254 deposits and 27,321 retraction pairs. All 12,051 bridge
moves passed the contact check.

### Results on 80 parts

The bridge rotation fix in `038b8108310b` reproduced every outcome
from `6c152b9ef2b5`. All 40 accepted previews and both Benchy policies
were byte-identical. The other 35 parts stopped at the same checks.
The [rotated hole fixture](#holes-in-a-rotated-bridge) exercises the
change directly.

We froze five more parts in manifest `2e1d7a87e663`. Studio used the
same orientation and presets. On all five, the first outer wall's
bounding box center agreed with the independent STL section at
Z = 0.1 mm to within 0.005 mm. Both builds gave the same results.

| New holdout | Layers or first failed check | Footprint error, mm² | Travel error, mm | Pair error |
| --- | --- | ---: | ---: | ---: |
| Cross-drilled part | 140 | 10.000 | −57.160 | +11 |
| Diagonal port | 30 | 2.203 | +13.875 | −13 |
| Inclined strut | Two missing islands on layer 174 | — | — | — |
| Perforated part | One unsupported bridge move | — | — | — |
| Triple arch | Five unsupported bridge moves | — | — | — |

The inclined strut tapers to a point at 35 mm. Studio ends at 34.6 mm
with a 0.5 mm wide section. It omits the last 0.3 and 0.1 mm wide
sections. We kept both sections in the input and counted the failure.

Across all 80 parts we compared `2de40cc1d285` with `038b8108310b`.
Both accepted **42 parts** with 3,940 physical layers. The other 38
had 14 unsupported bridge failures, ten missing islands, nine
cantilevers, two detached islands, two incomplete contours and one
unbalanced shell. The table excludes those 38 and Benchy.

| Absolute error across accepted parts | Before solid grouping | With grouping and rotation |
| --- | ---: | ---: |
| Overall footprint, mm² | 3,980.908 | 3,978.722 |
| Floating vertical shell footprint, mm² | 744.507 | 737.544 |
| Internal solid footprint, mm² | 762.211 | 762.049 |
| Bridge footprint, mm² | 2,021.215 | 2,021.215 |
| Extruding path by layer, mm | 3,907.683 | 3,902.692 |
| Filament by layer, mm | 145.179 | 145.097 |
| Travel by layer, mm | 24,344.597 | 24,327.909 |
| Retraction pairs by layer | 1,222 | 1,222 |

The 32 unchanged listings include both new accepted holdouts. Seven
footprints improved and three worsened. Summing absolute errors in
whole-part travel gives 7,839.775 → 7,861.593 mm. No part changed
its retraction count.

For the full sequence from the [wall fitting baseline](#results-on-70-parts)
(`8cb9781202b1`) to `038b8108310b`, 70 parts have a common reference
and 37 passed both builds. Footprint error fell on 32, rose on five
and totaled 3,979.541 → 3,708.981 mm². The sum of absolute layer errors
fell from 4,193.314 to 3,840.543 mm of extrusion, 157.441 to 141.507 mm
of filament, 26,139.173 to 23,141.381 mm of travel and 1,283 to 1,138
retraction pairs. Whole-part travel error grew on 16 of the 37 parts.

Independent readers verified all 84 accepted corpus listings and both
Benchy policies. The 42 current corpus listings contain 2,509,787
deposits and 28,177 retraction pairs. All 12,759 bridge moves passed
the contact check.

## Air bridge spacing

[Studio's surface pass](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/LayerRegion.cpp#L829-L871)
uses the scaled solid spacing for closing and for dividing the banks
between bridges with different directions. Our air detector used the
spacing rounded to a whole micrometre. For a 0.42 × 0.20 mm rounded
line the two pitches are 377.07 and 377 µm. The difference matters
before the [row walk](#holes-in-a-rotated-bridge).

The [air detector](../crates/slicer/src/bridge/candidates/air.rs)
uses the same 10 nm pitch conversion as internal bridges. For two
walls of 420 and 450 µm, Studio truncates the outer width from float
millimetres to 41,999 ticks. Half that width plus 37,707 and 40,707
spacing ticks gives a 994.135 µm shell. The solid wave can travel
1,405.919 µm and the sparse wave 407.07 µm. The closing radius is
141.543 µm. A single wall still uses the inner spacing for sparse
expansion. We leave the wall-free reach at zero. Studio assigns a
small epsilon in that case. The disconnected-bank guard, contact
checks and material partition remain in force.

### A shared bank

Two 2 × 6 mm bridge bodies compete for a 1 mm rectangular bank.
The left one starts at X = 0. We replayed the tagged
[partition](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/LayerRegion.cpp#L432-L564)
with Clipper 6. The bodies expand in steps of a quarter pitch.
Both reach the last strip on step six, so the first group gets it.
The table gives the dividing X coordinate in µm.

| Solid pitch, µm | Step, µm | Left group first | Right group first |
| ---: | ---: | ---: | ---: |
| 377.07 | 94.2675 | 2,528.66 | 2,471.34 |
| 376.86 | 94.2150 | 2,528.93 | 2,471.08 |
| 377.00 | 94.2500 | 2,528.75 | 2,471.25 |

The C++ control agreed with rounded front positions across 41
gap widths, three pitches and both orders. The Rust regression
checks both sides of the boundary for 999, 1,000 and 1,001 µm gaps
at all three pitches and both orders. This checks distances and tie
priority. The bodies are rectangles, so the test cannot establish
equivalence on curved anchors or orphan reassignment.

The [Bridge inputs projection](../crates/slicer/src/bridge/candidates.rs)
includes the air parameters only for layers that can contain an
air bridge. The sparse support pitch is independently enabled.
**Slices → Bridge seeds** shows the solid pitch, shell and sparse
reach. With sparse detection off, changing the layer height from
200 to 201 µm or changing the wall count recomputes the test bridge.
The bed stays cached, as does a classified layer with no bottom face.
Undo recovers the first result.

### Repeating the 80 parts

We compared `038b8108310b` and `54ce1bfc1aac` on all
[80 inputs](#results-on-80-parts). Every reference and baseline
measurement reproduced. The same 42 parts passed on 3,940 physical
layers, with 34 byte-identical previews. Of the eight that changed,
four footprints improved, three worsened and one stayed equal.
These totals exclude the 38 rejected parts and [Benchy](benchy-x1c.md#air-bridge-spacing).

| Absolute error across accepted parts | Previous | With air spacing |
| --- | ---: | ---: |
| Overall footprint, mm² | 3,978.722 | 3,978.450 |
| Bridge footprint, mm² | 2,021.215 | 2,020.794 |
| Bottom surface footprint, mm² | 83.985 | 84.401 |
| Internal solid footprint, mm² | 762.049 | 762.047 |
| Extruding path by layer, mm | 3,902.692 | 3,902.313 |
| Filament by layer, mm | 145.097 | 145.084 |
| Travel by layer, mm | 24,327.909 | 24,350.646 |
| Retraction pairs by layer | 1,222 | 1,225 |

The cap accounts for 0.271 mm² of the 0.272 mm² overall improvement.
Its bridge disagreement fell by 0.394 mm² while bottom surface
disagreement grew by 0.278 mm². Its travel error rose from +359.875
to +372.338 mm and two more pairs appeared. The knob gained one pair
and its travel error shifted from −18.509 to −8.243 mm. The largest
footprint regression was 0.0011 mm² on the wheel.

Across the 37 parts that also passed the [wall fitting baseline](#results-on-70-parts),
32 footprints improved and five worsened. Their sum fell from
3,979.541 to 3,708.710 mm². Absolute travel error summed by layer
fell from 26,139.173 to 23,164.118 mm, while the error in whole-part
filament grew on 19 of those parts.

The independent readers verified all 84 accepted corpus listings and
both Benchy policies. The 42 current corpus listings contain 2,509,800
deposits and 28,180 retraction pairs. All 12,761 bridge moves passed
the contact check.

### Triple arch contact regression

The rejected triple arch still has 849 bridge moves and four
unsupported ends. Unsupported starts increased from one to three.
We inspected the diagnostic paths without exporting a listing.
The coordinates below are in the same XY frame as Studio G-code,
2 mm lower in Y than the object's contact report.

| Floating shell tip on layer 70, mm | New tip, mm | New bridge start on layer 71, mm | Contact gap, mm |
| --- | --- | --- | ---: |
| (125.580, 121.069) | (124.891, 121.067) | (125.927, 121.240) | 0.214 |
| (115.228, 121.071) | (114.536, 121.067) | (115.571, 121.240) | 0.217 |

Two short floating paths shifted to the other side of their openings.
The starts above shifted by +0.081 mm in X and +0.045 mm in Y. The
nearest supporting centerlines went from 0.294 and 0.290 mm away to
0.641 and 0.644 mm. The reference has a longer floating shell at
Y ≈ 121.04 mm and a continuous bridge from X = 125.977 to 114.123 mm
at Y = 120.985 mm. This isolates a contact difference across two
layers. The origin of the difference in floating shell extent remains
open. Both builds block export.

## Bridge anchors and wave expansion

The [triple arch regression](#triple-arch-contact-regression) begins
before path fitting. Studio
[cleans each expanded candidate](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3599-L3607)
against total fill and top skin. It then
[requests a rim below each one](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3640-L3658).
An air bridge can still win the shared material at printing time.

### Rim support and ownership

We replayed the tagged operations with the same restricted span and
lower partition. At local X = 15.05 mm the expanded span on layer 71
starts at Y = 2.956 mm. The near-wall band below ends at 3.12397 mm.
Their common strip centers at emitted Y = 121.040 mm. Reserving the
air anchor before cleaning moved the start to 3.406 mm, eliminating
the entire strip. A second control with an 8 mm square, a 450 µm bank
and a 377.07 µm pitch has the same failure. The span starts at 2.95 mm
and the lower band ends at 3.12697 mm.

**Bridge areas** now keeps each [expanded span](../crates/slicer/src/bridge/expansion.rs)
on the 10 nm grid. **Bridge rim** reads only those outlines one layer
above, shrinks them separately and intersects their borders with the
current near-wall area. Touching spans retain both facing borders.
A cache test moves the edge of one unprinted anchor without changing
the printed footprint. Only the rim immediately below recomputes.
Undo reuses its first result. The projected skin fallback still uses
the printable footprint.

The [assignment](../crates/slicer/src/bridge/expansion/ownership.rs)
uses Studio's [fill comparator](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L93-L109)
for same-tool rectilinear bridges. Higher directed angles go first,
then smaller spacing, width and height. On equal angles a 0.50 mm
solid line at 0.20 mm height wins over a 0.4 mm round strand at 95%
bridge flow. The adjusted spacing is 0.434226 mm against 0.439872 mm.
At 100% the round strand wins, 0.450000 against 0.457080 mm.
The scan key needs only the comparison outcome on competing layers.
Air rows recover native contours after this decision and clip away
transferred material with the 0.1 µm margin. The union used to cut
ordinary solids, residual fill and bridge history remain independent
of reassignment.

We transfer only classified internal solid. Bottom faces stay with
air contact checks. A bank extending into sparse material is reserved
once. A separate 8 mm wide fixture would otherwise double-count
2.8 mm². Identical thick fills can merge in Studio. We retain distinct
contact checks and leave tied anchors with air. Our direction settings
still force both bridge roles. Studio overrides air separately.
Angles here have millidegree resolution. A one-tick tilt across
7.58 mm can change Studio's priority without changing our angle.

The arch now has a floating path from X = 116.242 to 123.895 mm
at Y ≈ 121.04 mm. The lower thick row runs across X = 114.128–125.972
at Y = 120.981 mm, within 0.004 mm vertically of the reference. The
opposite edge remains different. Its equal-angle tie is unresolved.

### Wave and classification controls

[Seed clipping](../crates/slicer/src/geometry/fine/waves.rs) rejoins
two pieces of a loop at its artificial cut before adding caps.
[Round offsets](../crates/slicer/src/geometry/fine/offset.rs) use
Clipper 6 angular step counts and remove collinear vertices at each
step. At [unambiguous nonhorizontal cuts](../crates/slicer/src/geometry/fine/waves/cuts.rs)
the tagged Clipper2 truncates the crossing. Horizontal cuts still use
rounding. The affine expression uses fused arithmetic as in the
arm64 control. Disabling contraction in the C++ control changed 72
axis-aligned cases. Duplicate ends, snapped vertices and ambiguous
edge pairs keep the kernel result.

The tagged [wave implementation](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/RegionExpansion.cpp)
was run on synthetic shapes. Exact matches require the same vertices
and winding up to cyclic start and ring enumeration.

| Family | Active | Before | Rejoin | Round offsets | Open cuts |
| --- | ---: | ---: | ---: | ---: | ---: |
| Axis-aligned banks | 648 | 270 | 324 | 516 | 648 |
| Banks surrounding openings | 252 | 230 | 230 | 242 | 242 |
| Eight tilted bank directions | 384 | 0 | 0 | 11 | 367 |

Four more openings produced no seed in either implementation.
Ten differences begin at the offset of a tilted hole. Seventeen begin
during a Boolean clip against the receiving bank, even when supplied
identical starting contours in the comparison program.

[Narrow-solid detection](../crates/slicer/src/solid/grouping.rs)
tests each parent with its holes at the 3 mm inset using miter limit
3. It uses the native grouped outline when its projected island is
unique. Merges, splits, collapsed holes and duplicate projections use
the actual projected material. The classifier matched the tagged
offset on 192 inputs including a core at the 6 mm threshold, notches,
hollow parts and small spikes. The eight captured layers retained
their classifications.

### Results on the same 80 inputs

The builds `54ce1bfc1aac` and `11226b01eb92` used every previous
reference. All 80 baseline results reproduced. These parts are now
regression controls. Three more parts pass the unchanged checks. No
previously accepted part became blocked.

| Newly accepted part | Layers | Missed contacts before | Bridge moves now | Footprint error, mm² | Bridge error, mm² | Travel error, mm | Pair error |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Cover, eleventh batch | 30 | 456 | 1,597 | 15.545 | 15.152 | −7.440 | −1 |
| Perforated part | 35 | 1 | 771 | 593.100 | 945.220 | +92.021 | +6 |
| Triple arch | 75 | 7 | 797 | 159.136 | 159.796 | +139.918 | +15 |

On the cover all 456 misses occurred on layer 26. The rim correction
alone recovered contact. The diagnostic bridge disagreement was still
1,151.813 mm². Resolving ownership reduced it to 15.152 mm². On the
perforated part the final missing contact on layer 28 recovered after
the round offset and classification changes. Its overall footprint
agreement remains only 94.992%. Measurements before a failed check use
diagnostic paths. No failed preview was exported.

Across the **42 common accepted parts** and their 3,940 physical layers,
21 footprints improved, eight worsened and 13 listings were byte-identical.
The new parts are excluded from both columns.

| Absolute error | Before | After |
| --- | ---: | ---: |
| Overall footprint, mm² | 3,978.450 | 3,976.821 |
| Bridge footprint, mm² | 2,020.794 | 2,020.745 |
| Sparse footprint, mm² | 1,173.302 | 1,171.194 |
| Floating vertical shell footprint, mm² | 737.544 | 741.914 |
| Internal solid footprint, mm² | 762.047 | 764.497 |
| Extruding path by layer, mm | 3,902.313 | 3,906.392 |
| Filament by layer, mm | 145.084 | 145.265 |
| Travel by layer, mm | 24,350.646 | 24,274.395 |
| Retraction pairs by layer | 1,225 | 1,229 |

The gear improved by 2.143 mm². The screw worsened by 2.117 mm².
On screw layer 357 the floating loop changed from a fitted 27.531 mm
path to a constant-width 33.041 mm path. Studio extrudes 27.524 mm
there. The first change is in the support rim from layer 358.

Independent readers verified 89 listings including [both Benchy
policies](benchy-x1c.md#bridge-anchors-and-wave-expansion). The 45
current parts produced 2,611,624 deposits and 30,169 pairs across
4,080 layers. All 16,034 bridge moves passed the contact check.
The 35 remaining failures include 11 unsupported bridges, 10 missing
islands, nine cantilevers, two detached islands, two incomplete contours
and one unbalanced shell. The baseplate still fails with three missed
bridge moves, down from four.

## Native bridge rims and narrow bands

The [bridge rim](../crates/slicer/src/solid.rs) carries a 10 nm
outline alongside the projected material. Solid grouping unions the
rim with the body before snapping. A screw regression on layer 357
exposed a false slit less than 0.19 µm wide when the rim was snapped
first. The fitted shell now measures 27.531 mm against Studio's
27.524 mm. In a separate sloped bank test rounding 225.60 µm to
226 µm used to reject a valid crossing. A real 2 µm hole still blocks
the connection.

The [Classic band boundary](../crates/slicer/src/classic/band.rs)
follows PerimeterGenerator.cpp 1399–1448. It contracts the same
remainder as the printable infill and returns only the distance left
after subtracting overlap. The top cap stays unexpanded. All eight
captured boundaries matched the tagged vertices. We still intersect
the projected band mask on the object grid. Studio's finer parent clip
and the monotonic top-surface case remain separate work. An empty
narrow selection removes wall geometry and flow from the boundary
cache key. The Slices graph shows this stage and its consumers.

For [wave cuts around holes](../crates/slicer/src/geometry/fine/waves/cuts.rs),
the tagged square offset and truncating intersections apply only with
a unique clockwise contour and a complete matching sequence. All 252
surrounding-bank cases and 192 additional translated and rotated
hole controls matched. In the previous seed suite 1,267 of 1,284
nonempty cases now match, up from 1,257. Four further cases stayed
empty. The 17 outstanding differences start at the receiving-bank
Boolean clip.

[Fitted turns](../crates/slicer/src/solid/continuity.rs) use a native
parent and its holes when the projected island has one unambiguous
source. A merge, split, collapsed hole or duplicate falls back to the
projected contour. Monotonic passes do not read this input. A native
edit that leaves the projected clip identical invalidates only the
ordinary fitted turn stage. Restoring the previous value reuses it.

On Benchy layer 192 rounding a short edge before the two turn offsets
moved an inset tip by 18 µm. The tagged sweep on the rounded outline
also accepted the resulting extra 17.068 mm stroke. Preserving the
boundary reduced the internal solid path from 352.364 to 335.143 mm
against 335.140 mm in Studio. In a seven-vertex synthetic control a
core that should stop at 6,599.83 µm reached 6,600.23 µm after rounding.
The corrected sweep excludes the center row. Pitch fitting and the
original raster clips still use the object grid.

### Earlier 80 parts and four unseen controls

Builds `11226b01eb92` and `9464fe7dba22` reproduced every earlier
baseline. The 35 blocked cases and their diagnostics stayed unchanged.
Across the 45 accepted parts and 4,080 layers, 28 footprint errors fell,
12 rose and five listings were byte-identical. The screw improved by
2.162 mm². The perforated part worsened by 1.454 mm². The wheel added
235.475 mm of travel and 13 pairs.

| Absolute error, earlier accepted parts | Before | After |
| --- | ---: | ---: |
| Overall footprint, mm² | 4,744.601 | 4,743.331 |
| Bridge footprint, mm² | 3,140.913 | 3,140.913 |
| Floating vertical shell footprint, mm² | 1,014.131 | 1,006.808 |
| Internal solid footprint, mm² | 1,611.638 | 1,622.980 |
| Extruding path by layer, mm | 5,527.541 | 5,464.030 |
| Filament by layer, mm | 204.726 | 202.837 |
| Travel by layer, mm | 25,804.103 | 25,841.764 |
| Retraction pairs by layer | 1,319 | 1,317 |

Four previously unseen procedural solids were evaluated after freezing
the implementation. The input manifest starts with `cfaf53adf652`.
These tilted thresholds add no new real-world model families.

| Control | Layers | Previous difference, mm² | Current difference, mm² | Bridge difference, mm² | Travel error, mm | Pair error |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Double window, 29° | 37 | 0.599 | 0.592 | 0.293 | −16.574 | +3 |
| Offset neck, 38° | 30 | 74.780 | 74.776 | 57.195 | −1.726 | 0 |
| Stepped rib, −21° | 42 | 2.989 | 2.992 | 0.528 | +17.819 | +5 |
| Seven-sided collar, 17° | 35 | 3.044 | 3.042 | 0.470 | −51.956 | −1 |

Independent readers verified 100 listings including [both Benchy
policies](benchy-x1c.md#native-bridge-rims-and-narrow-bands). The
49 accepted candidate parts contain 2,625,794 deposits and 30,717
retraction pairs on 4,224 physical layers. All 16,784 bridge moves
passed the separate contact check. The offset neck shows why that
check and agreement with Studio should be measured independently.

## Native band clipping and loop openings

The [Benchy measurements](benchy-x1c.md#native-band-clipping-and-loop-openings)
use the same Studio listing as the preceding comparison. The following
checks isolate the clipping, simplification and seam decisions before
looking at the effect of those decisions on motion.

### Keeping the original boundary

Classic supplies the projected no-overlap boundary and the original
10 nm boundary. Narrow bands and fitted rows keep separate parent maps.
Following [Fill.cpp](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L864),
the narrow stage intersects the limit with its parent expanded by 10
working ticks. This expansion is a clipping allowance. A one-to-one
match of islands and holes is required. After taper subdivision, each
stroke must still lie in both the printed island and the original cut.
An ambiguous match or a failed containment check falls back to the
projected calculation. The tests include opposing notches that merge
after rounding and a slit that vanishes on the printed grid.

Two shoulders separated by one working tick have the same projected
vertices but leave 11 and 9 segment sites after cleanup. Of 44 captured
groups on eight layers, 35 cuts and 40 final site sets match the tagged
code, including seven empty sets. Supplying the same expanded parent
to both clippers makes every cut agree. The first difference is the
union after offsetting.

An isolated experiment using Clipper 6.2.9 active-edge ordering,
scanbeam rounding and intersection rules for that union matched all
44 cuts and site sets. Agreement on symmetric and rotated inlets and
caps rose from 4,001 to 4,400 of 4,400. Two intermediate outlines still
differed by a vertex removed during simplification. These results
apply to the experiment only. We left the shared clipping kernel
unchanged.

### Junctions and opening a loop

The [junction generator](../crates/slicer/src/solid/bands/junctions.rs)
uses Studio's strict radial snap threshold of 499 working ticks.
Comparing a center bead to the same quantized nodes as the other beads
eliminates a spurious branch on a straight strip. It still requires a
coincident center where we lack the full transition metadata. When
multiple native points map to one sample, the printed coordinate is
the only unambiguous position.

The directional simplifier sees a closed contour in extrusion order,
including the last center bead. It tests the accumulated signed area,
local distance to the line and extrusion area before restoring the
canonical order. The pinned C++ replay agreed on all 132 directional
threshold cases. In a separate replay on the previous clipped inputs,
556 captured islands and 689 synthetic shapes yielded 1,237 fitted
results and eight fallbacks. Of 3,750 fitted paths, 3,239 had identical
ordered vertices. At the first disagreement on each of the other 511
paths Rust retained an extra vertex. No winding flips, lost closed
chains or material escapes were observed.

We also bound the signed area of the fan on the printed grid. For
example, rounding two vertices from 18.70 to 19 µm changes the
representative height from 24.93 to 25.33 µm. The printed check keeps
the second vertex. This 25 µm limit does not bound the distance of
every omitted point from the final chord. One measured distance was
35.36 µm.

The [opening map](../crates/slicer/src/solid/bands/openings.rs) keeps
the original simplified junctions as candidates in printing order.
Subdivision cannot introduce a new candidate. Different widths at
the closure keep the seed. Ordinary fitted loops measure distance from
the object center on the working grid. Floating loops still use
support below. Taper subdivision and final trimming use the printed
grid, which can still give different endpoints from Studio.

In the Slices graph, **Narrow strokes** supplies separate artifacts
for paths, groups and openings. **Solid strokes** reads paths and
groups. **Shell seams** reads only the openings of ordinary fitted
loops that survived assembly. A cache test changes a native junction
without changing any printed point. The ordinary seam recomputes,
the floating seam reuses its result and restoring the original
junction hits the previous entry.

### Results on 86 parts

The previous build `9464fe7dba22` reproduced all 84 earlier results
against identical reference files. Build `75a348d9ed19` preserved all
35 blocks with identical diagnostics. Across the 49 accepted parts
and 4,224 physical layers, 36 footprint errors fell and 11 rose.
Two listings were byte-identical. The largest decrease was 4.905 mm²
on the cap and the largest increase was 0.052 mm² on the upright panel.
The enclosure traveled an additional 101.910 mm less than Studio.

| Absolute error, earlier accepted parts | Before | After |
| --- | ---: | ---: |
| Overall footprint, mm² | 4,824.733 | 4,811.870 |
| Bridge footprint, mm² | 3,199.399 | 3,199.399 |
| Floating vertical shell footprint, mm² | 1,319.285 | 1,288.641 |
| Internal solid footprint, mm² | 1,932.435 | 1,916.891 |
| Extruding path by layer, mm | 5,469.960 | 5,468.289 |
| Filament by layer, mm | 203.123 | 202.891 |
| Travel by layer, mm | 26,287.452 | 26,067.723 |
| Retraction pairs by layer | 1,332 | 1,317 |

Two new procedural controls were frozen separately under input manifest
`8a0830c5605f`. An eccentric tapered sleeve exercises nested bands and
hole winding. A sinuous rib varies in width and has a curved centerline.
Neither adds an unseen real-world model family.

| Control | Layers | Previous difference, mm² | Current difference, mm² | Travel error, mm | Pair error |
| --- | ---: | ---: | ---: | ---: | ---: |
| Cam sleeve, −13° | 29 | 18.795 | 18.773 | +9.351 | −2 |
| Sinuous rib, 27° | 19 | 8.308 | 8.305 | −1.034 | −1 |

The independent readers verified 104 listings, including both Benchy
routes. The 51 accepted candidate parts contain 2,666,056 deposits
and 30,926 retraction pairs on 4,272 layers. All 16,784 bridge moves
passed contact checks.

## Centered cuts, hole openings and wall chords

### Which layer owns a horizontal face

Studio [centers the model](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Model.cpp#L3527)
before [intersecting the mesh](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/TriangleMeshSlicer.cpp#L195-L225).
The two decisions in [Cut](../crates/slicer/src/stages.rs) are independent.
`SectionZ::Centered` subtracts the bounding box center in single precision
and restores the translated center at the [intersection](../crates/mesh/src/slice.rs).
This preserves the original welded indices for topology and visibility.
`PlaneSide::Below` resolves a remaining exact tie in favor of the material
just below the plane. An upper face stays on that layer. A new bottom
starts on the next one. Imported Bambu profiles use both choices. Both
participate in the cut key and the X1C export check. Direct coordinates
remain the default for other callers.

On the perforated part, bases at 1.7, 4.5 and 5.5 mm move from layers 9,
23 and 28 to 10, 24 and 29. The extra bridge on layer 31 disappears.
Choosing the side alone left a turn short of support by 13.356 µm. On Benchy,
the nominal 0.3 mm bottom becomes 0.299999237 mm in the centered frame
and stays on layer 2. A deck at 8.5 mm stays on layer 43.

### Hole contours and printable curves

The [post-gap opening](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PerimeterGenerator.cpp#L1392-L1418)
goes through [closed contour simplification](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ExPolygon.cpp#L231-L250).
On a clockwise hole with a flat minimum, the left endpoint starts the
split. Restoring that vertex in [the fill interior](../crates/slicer/src/geometry/fine.rs)
raised exact agreement with a pinned C++ replay from 307 to 516 of 516
procedural cases and from two to eight of eight captured contours.
A changed opening can change the nearest-guide votes. One heading moved
from 172.345° to 6.355°, close to Studio's 6.33°.

Studio can keep circular arcs. Our [Classic wall projection](../crates/slicer/src/classic/arcs.rs)
must also pass checks on the final linear segments. If rounding fails,
retry the same fitted circle and endpoints with one, two, four or more
extra chords. Reserve half a grid diagonal for rounding and respect
the minimum segment length. Each proposal must still pass circle and
two-way contour checks. A 5 mm radius test needs 14 chords instead
of 13. A larger control exhausts the retries and retains its source.
In an isolated Benchy replay, 96 additional outer and 85 additional
inner arcs passed on 98 layers. Every previously accepted projection
was identical. Two changed walls invalidate sparse connections under
the existing clearance rule. See [the layer measurements](benchy-x1c.md#centered-cuts-hole-openings-and-wall-chords).

### Results on 90 parts

The previous build `75a348d9ed19` reproduced all 86 earlier results.
Four synthetic controls were frozen under manifest `9920ad672816` before
generating fixed-axis references. They add geometry and midpoint tests
without adding a new real-world family.

| Control | Layers | Previous difference, mm² | New difference, mm² | Travel error, mm | Pair error |
| --- | ---: | ---: | ---: | ---: | ---: |
| Open sector | 19 | 37.322 | 37.322 | +3.730 | 0 |
| Punched link | 13 | 16.143 | 16.143 | −28.836 | +1 |
| Stepped bushing | 26 | 440.601 | 38.540 | −170.704 | −5 |
| Twin-pier shelf | 39 | 250.645 | 0.452 | −0.949 | 0 |

Both builds accepted 55 parts. Only the 54 accepted by both enter the
paired totals below, over 4,271 physical layers. The first two rows sum
symmetric differences. Remaining rows sum absolute errors per layer.

| Paired error | Previous | New | Parts improved | Parts worse |
| --- | ---: | ---: | ---: | ---: |
| Overall footprint, mm² | 5,575.552 | 3,857.869 | 35 | 7 |
| Bridge footprint, mm² | 3,643.904 | 2,031.876 | 9 | 1 |
| Extruding path, mm | 7,285.515 | 3,126.058 | 31 | 10 |
| Filament, mm | 263.699 | 118.591 | 29 | 12 |
| Travel, mm | 27,066.810 | 26,051.465 | 18 | 21 |
| Retraction pairs | 1,401 | 1,219 | 13 | 3 |

The perforated part improved from 594.367 to 13.899 mm². The cap
regressed from 724.929 to 752.422 mm² and the wheel from 371.981
to 377.205 mm². The enclosure improved from 383.900 to 152.644 mm²
but traveled 870.651 mm farther than Studio.

Three diagnostics changed. The holder now passes after the hole
correction resolved an unsupported turn on layer 22. The clamp now
blocks on layer 9. Both the new geometry and Studio's listing reach
3.099 mm beyond support there, exceeding our 3 mm cantilever limit.
The power part remains blocked on layer 16, with eight unsupported
bridges instead of four after Z centering. The other 33 blocked cases
have identical diagnostics.

Both independent readers verified 112 listings including the two
Benchy routes. The 55 accepted parts in build `ff9bcaf6711b` had
2,926,614 deposits, 31,935 retraction pairs and 18,280 bridge moves
on 4,346 layers. No bridge contact check failed on those listings.

## Internal bridge row precision

Studio [constructs a bridge polygon](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3525-L3616)
before [grouping the fill](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L460-L471)
and fitting the rows. Previously we projected the clipped internal
polygon to 1 µm before rotation, fitting and turn offsets. The 10 nm
outline used by the layer below can include extra landing material.
Using that outline directly would put some rows outside their group.

[Bridge areas](../crates/slicer/src/bridge/expansion.rs) now retains
the cut after clipping to printable fill and removing earlier groups.
It collects cuts by directed sweep and checks them against the final
assignment after shared air banks change hands. Each island must
project to exactly one complete island including its holes, with no
extra components. If any match fails the group keeps its final
micrometre mask. The lower rim, fill residuals and history keep their
own projections. Only the internal surface input to
[Bridge rows](../crates/slicer/src/bridge/raster.rs) carries the detail.
Slices reports how many islands used the working grid.

For a 6 × 2.252 mm rectangle with a 450 µm pitch and 400 µm nominal
width, five intervals fit at 450.39 µm. The pinned rectilinear offsets
of 22.5 and 202.5 µm put the return at X5.775 mm. At X5.351 mm a
450 µm lower strand has 1 µm of overlap. The earlier X5.776 mm return
is tangent. Adding 0.25 µm around the cut changes fitted width from
400.39 to 400.49 µm with an identical printable footprint key. The
row stage recomputes and an undo reuses the original fit. Other tests
reject an opposite sweep, a missing island, a reassigned bank and a
collapsed hole.

### Results on 93 parts

The previous build `ff9bcaf6711b` and the candidate `a9ca05bbbcd5`
accepted the same 55 earlier parts and blocked the same 35 with
identical diagnostics. These totals use all 4,346 accepted physical
layers in that set, excluding the three new controls and Benchy.

| Paired error | Previous | New | Parts improved | Parts worse |
| --- | ---: | ---: | ---: | ---: |
| Overall footprint, mm² | 3,953.425 | 3,939.168 | 22 | 14 |
| Bridge footprint, mm² | 2,063.964 | 2,047.040 | 30 | 6 |
| Extruding path by layer, mm | 3,218.403 | 3,205.072 | 26 | 10 |
| Filament by layer, mm | 121.077 | 120.456 | 21 | 15 |
| Travel by layer, mm | 27,651.178 | 27,641.999 | 17 | 17 |
| Retraction pairs by layer | 1,272 | 1,271 | 1 | 0 |

Most of the gain comes from the lock. Its bridge difference fell from
12.431 to 0.038 mm² and its overall difference fell from 14.253 to
2.531 mm². The largest overall regression was the upright panel,
from 87.762 to 87.802 mm². [Benchy](benchy-x1c.md#internal-bridge-row-precision)
also had a small regression in overall area.

The three new procedural solids were frozen under manifest
`b6cf70f8f865` and sliced at fixed axes with the same Studio build
and presets. All three expose internal roofs over sparse infill.

| Control | Result in both builds | Studio contact check |
| --- | --- | --- |
| Offset slots, −18° | 28 layers accepted | All 286 moves pass |
| Paired risers | 11 unsupported bridge moves on layer 10 | 13 gaps affecting 21 of 238 moves |
| Skewed terrace, 16° | 3 unsupported bridge moves on layer 22 | 25 gaps affecting 40 of 243 moves |

Offset slots improved from 159.209 to 159.202 mm² overall but its
bridge difference rose from 157.886 to 157.936 mm². The blocked
cases produced diagnostics only. Studio's gaps occur on the same
physical layers. The listings need not share the same contacts.

The independent readers verified 114 listings, including both Benchy
routes. The 56 accepted candidate parts contain 2,931,104 deposits
and 32,098 retraction pairs on 4,374 layers. All 18,623 bridge moves
passed the contact check. The previous binary reproduced all 90
earlier results. Nineteen of those parts had byte-identical listings
in both builds.

## Constructing bridges from the sparse lattice

[Studio clips the lower infill once](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3525-L3581)
and uses its finite segments to vote and extend sections to the nearest
strictly exterior anchors. We used the fine bank for votes but clipped
rounded paths against a projected bank for construction.

In the junction replay, clipping on the 10 nm grid agreed with the
tagged Clipper on all 80 finite segments across two samples. Holding
the body, sweep and section positions fixed, all 24 axis-aligned stops
changed and matched the pinned intersection calculation. On an angled
seed 11 of 24 still differ by one 10 nm unit. Studio intersects with
the scanline first and truncates the absolute coordinate. Our section
routine rounds a displacement and uses half-open crossings. Changing
the endpoint rule alone would double count some shared vertices.

A separate fixed-angle test makes the consequence visible. The
body ends at X5.286 mm and the next sparse guide lies at X5.28614 mm.
Rounding first puts the guide on the edge. The strict exterior search
then skips to X8 mm. With a 0.4 mm extension the correct right edge
is X5.68614 mm, a whole sparse pitch short of X8.4 mm. Studio then
unions the sections with a 0.1 µm safety offset. The tested final
coordinates are X5.68624 and X8.40010 mm respectively.

[Bridge construction](../crates/slicer/src/bridge/expansion/trace.rs)
now clips a complete provisional walk against the original bank.
It preserves finite direction separately from the heading adjustments
used by the vote. The layer key distinguishes a reconstructed lattice
from a walk with only some corners recovered. In the latter case the
finite object-grid paths still control construction. The lower layer
supplies guides only where the next layer needs them. Changing the
angle reuses that geometry, and a fixed angle skips sampling. Neither
the lattice nor the vote can certify support. The landing checks still
read actual paths and walls.

### Why the slotted plate still differs

The offset slots control isolates a separate direction error. On layer
23 both listings have one 48-move sparse chain on 13 horizontal rows.
Corresponding endpoints differ by up to 1.414 µm. On layer 24 the
measured bridge direction before the [intersection change](#shared-edges-in-bridge-candidates) was
4.639° and Studio's is 12.062°. Both listings have three chains.

| Layer 24 | Our listing | Studio |
| --- | ---: | ---: |
| Tracks | 81 | 87 |
| Fitted pitch, mm | 0.451074 | 0.455040 |
| Nominal span across the rows, mm | 37.44029 | 40.49915 |
| Fitted intervals before inset | 83 | 89 |
| Median turn distance to inner wall centerline, mm | 0.369870 | 0.369845 |

Projecting the same Classic surface at the two measured angles
reproduces both pitches to the precision of the listing. Each inset
removes two edge rows. Replaying the tagged clipper on our native bank
and chain yields the same 22 directed segments as Rust. The pinned
sampler and nearest-line vote produce the same 97 samples, 51 leftward
and 46 rightward, with no distance ties. Their average gives 4.639°.
This locates the discrepancy before the average. Changing the contour
vertices can change where the 2 mm sampling counter resets. The
reference G-code does not expose Studio's original voting polygon.

On identical projected inputs, a stepwise comparison against
[the candidate pass](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L2891-L2933)
matches the seed and the final close. The next intersection with the
original component adds one vertex in our kernel at (22.00180, 5.41100)
mm. Two edges share a start, end one grid unit apart and have no
interior crossing. The extra point lies at a slot's Y extremum, under
one working unit from the edge. Splitting the edge changes two votes.
The pinned projected replay gives 53 of 97 and 8.351°. With the 10 nm
Classic input contours both replays give 57 of 99 and 13.636°.
That still differs from the measured 12.062° by 1.574°. Neither
experiment establishes which contours Studio used at that step.

An independent control uses two trapezoids with a common vertex at
the origin. Their other sloped endpoints are (350000, 1799999) and
(350000, 1800000) in 10 nm units. A distant hole introduces a scan
at Y550000. The two X coordinates round to neighboring ticks even
though the true intersection is the shared endpoint. Clipper2 adds
(106944, 550000) and the tagged Clipper 6 keeps the edge intact.
This occurred in 57 of 338 variations of slope and hole height.
The intersection handlers limit the Y coordinate differently. Our
Clipper2 dependency uses the current scan band, whereas Studio uses
the ends of the two edges. In an isolated kernel replay, changing this
one clamp removed all 57 extra points and recovered two votes on the
projected control. The other 26 mismatches at half-unit slopes remained.
The production clipping library is unchanged. Removing nearby vertices
globally would also remove real corners.

### Results on 95 parts

The previous build `a9ca05bbbcd5` and candidate `5d1edc100524` accepted
the same 58 parts. The first 93 cases included 56 accepted parts and
4,374 accepted layers. The table excludes the two new controls and
Benchy. It measures the guide change alone.

| Paired error | Previous | New | Parts improved | Parts worse |
| --- | ---: | ---: | ---: | ---: |
| Overall footprint, mm² | 4,098.371 | 4,098.339 | 11 | 10 |
| Bridge footprint, mm² | 2,204.977 | 2,205.039 | 11 | 9 |
| Extruding path by layer, mm | 3,218.981 | 3,218.473 | 7 | 14 |
| Filament by layer, mm | 121.617 | 121.607 | 10 | 11 |
| Travel by layer, mm | 28,216.448 | 28,223.085 | 10 | 8 |
| Retraction pairs by layer | 1,281 | 1,280 | 1 | 0 |

The fitting improved from 0.815 to 0.629 mm². The cross-drilled part
regressed from 9.931 to 10.023 mm². The stepped bushing accounts for
5.753 mm of added absolute travel error by layer. The main reason for
the change is the corrected exterior stop in the geometric controls.
Total agreement with Studio moved little in either direction.

Of the 37 blocked parts, 36 have identical diagnostics. On the paired
risers the number of unsupported bridge moves fell from 11 to nine.
The 19.286° direction stayed the same, but the fitted width rose from
0.403 to 0.406 mm. Studio reports 0.403 mm. The layer 10 bridge
footprint difference in the diagnostic rose from 16.216 to 91.224 mm².
The two builds both blocked the preview. Neither result enters the
accepted totals.

Two new synthetic solids were frozen under input manifest
`58fa9c3f6c76` with the same fixed-axis Studio presets. Both gave
identical comparison measurements in the two builds.

| Geometry | Layers | Overall difference, mm² | Bridge difference, mm² | Travel error, mm | Pair error |
| --- | ---: | ---: | ---: | ---: | ---: |
| Flared elliptical bore, −7.5° | 34 | 145.659 | 112.132 | +120.930 | +29 |
| Bevelled rim, +7° | 32 | 103.673 | 18.948 | −0.725 | −1 |

Both independent readers verified all 118 listings, including the two
Benchy routing policies. The 58 accepted candidate parts contain
2,947,054 deposits and 32,339 retraction pairs on 4,440 layers. All
19,060 bridge moves passed the contact check. The previous binary
reproduced all 93 earlier results. Among those, 35 parts produced
byte-identical listings across the two builds.

### Combined effect of cut, wall and bridge changes

The following comparison starts with build `75a348d9ed19` immediately
before the centered cuts, hole openings and wall projection changes.
The final build is `5d1edc100524`. Of the 90 cases measured at both
endpoints, 54 passed both, on 4,271 physical layers. Every included
pair has the same layer count and Studio listing digest. The holder
and clamp changed acceptance as described [above](#results-on-90-parts).
The five later synthetic controls have no baseline at the earlier
endpoint and are excluded.

| Paired error | Earlier | Current | Parts improved | Parts worse |
| --- | ---: | ---: | ---: | ---: |
| Overall footprint, mm² | 5,575.552 | 3,843.992 | 41 | 9 |
| Bridge footprint, mm² | 3,643.904 | 2,015.954 | 33 | 7 |
| Extruding path by layer, mm | 7,285.515 | 3,113.773 | 37 | 13 |
| Filament by layer, mm | 263.699 | 117.885 | 33 | 16 |
| Travel by layer, mm | 27,066.810 | 26,048.690 | 23 | 24 |
| Retraction pairs by layer | 1,401 | 1,217 | 13 | 3 |

Most of the gain comes from the earlier surface and layer corrections.
The [matched Benchy](benchy-x1c.md#constructing-bridges-from-the-sparse-lattice)
regressed over these same edits. Overall difference rose from 71.121 to
73.820 mm² and the net travel gap from +16.793 to +75.757 mm. Its
bridge difference fell from 13.377 to 13.350 mm².

## Shared edges in bridge candidates

The final [intersection of a closed seed with its original component](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L2932)
can change the direction vote without changing which islands it covers.
The [offset slots](#why-the-slotted-plate-still-differs) isolate one
such case. A hole introduces a scan level where two edges first sort
at different integer X positions. The edges meet only at their common
top. Clipper2 clamps the intersection to the current scan band.
[Studio's Clipper 6.2.9](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/clipper/clipper.cpp#L354-L427)
allows it to reach the actual top of both edges.

The [working-grid intersection](../crates/slicer/src/geometry/fine/candidate.rs)
replays the rounded order of the two incident edges. It requires the
clamped point to coincide with the first separation, verifies the
computed intersection and preserves any vertex found in the inputs.
It then checks horizontal cuts, including those exposed by the first
pass. Studio rounds the signed displacement from the higher-Y endpoint
away from zero on a half tick. Rounding the absolute X coordinate can
give the wrong answer after a translation or reflection.

Both operations check the affected triangle for other boundaries before
changing a vertex. The candidate stage still returns the normalized
object-grid mask. Only its stage version changed. Source masks, clipped
guides, printed contact checks, routing and the emitter keep their
existing interfaces. A shutdown change reused all 240 layers of **Bridge
candidates**, **Bridge areas** and both **Bridge rows** calculations.

### Intersection controls

The [regressions](../crates/slicer/src/geometry/fine/candidate/tests.rs)
include a real corner inserted exactly at the apparent split. Both
inputs give the same uncorrected intersection. Only the case without
the original corner loses the extra vertex.

The table compares complete rings with the pinned C++ kernel up to
cyclic rotation and ring order, preserving winding. These groups
overlap. They are separate from the model comparisons.

| Intersection cases | Count | Different before | Different after |
| --- | ---: | ---: | ---: |
| Trapezoids with varied slopes and slot heights | 338 | 83 | 0 |
| Same cases with reflections and operand swaps | 2,704 | 389 | 57 |
| Varied widths, slots, endpoint gaps and orientations | 5,720 | 370 | 14 |
| Deliberate corners and crossings | 24 | 1 | 1 |
| Crossing two nonhorizontal edges | 8,976 | 1,040 | 1,040 |
| Randomized translations, slopes, heights and offsets | 22,000 | 923 | 146 |

The original 83 differences comprised 57 extra splits and 26 rounding
ties. Every changed output in these comparisons matched the pinned
kernel. The remaining 57 and 14 in the two transformed sets share
bottom endpoints. Their order in Studio can depend on which operand
enters the sweep first. The correction leaves these, genuine interior
crossings and numerically uncertain intersections alone.

### Results on 98 parts

The previous build `5d1edc100524` reproduced every earlier reference
and result. Both builds accepted the same 59 parts and blocked the
same 39 with identical diagnostics. The candidate `f3bda724cf32`
changed four accepted listings. The other 55 were byte-identical.

| Sum of paired errors | Previous | Candidate | Parts improved | Parts worse |
| --- | ---: | ---: | ---: | ---: |
| Footprint, mm² | 4,435.769 | 4,426.794 | 3 | 1 |
| Bridge footprint, mm² | 2,402.296 | 2,392.957 | 3 | 1 |
| Extruding path by layer, mm | 3,382.114 | 3,360.798 | 2 | 2 |
| Filament by layer, mm | 127.811 | 126.828 | 3 | 1 |
| Travel by layer, mm | 28,967.867 | 28,917.296 | 3 | 1 |
| Retraction pairs by layer | 1,331 | 1,334 | 0 | 1 |

These totals include one newly accepted test geometry. On just the 58
previously accepted parts the footprint difference **increased** by
12.409 mm² and bridge difference increased by 14.435 mm². The new
blind pockets account for the overall improvement. The table below
shows the principal heading of long straight bridge moves and the
bridge footprint difference on the affected layers.

| Part and physical layer | Previous | Candidate | Studio | Previous mm² | Candidate mm² |
| --- | ---: | ---: | ---: | ---: | ---: |
| Offset slots, 24 | 4.6° | 8.4° | 12.1° | 157.936 | 157.271 |
| Stepped bushing, 12 | 168° | 162° | 156° | 25.294 | 23.078 |
| Gear, 94 | 8.7° | 4.4° | 9.0° | 15.931 | 33.247 |
| Blind pockets, 32 | 156.3° | 160° | 160° | 16.056 | 0.262 |

On the blind pockets the difference on layer 33 also fell from 8.028
to 0.053 mm². The three new controls used the frozen manifest
`09460c337516` and fixed axes. The through-port wedge failed bridge
contact on seven moves, the tiered roof on two. Neither contributed
to the accepted totals.

Both independent readers verified all 120 listings, including the
two Benchy routes. The accepted candidate set covers 4,481 layers,
2,952,940 deposits, 32,540 retraction pairs and 19,847 bridge moves.
Every bridge move passed the contact check. Both Benchy routes kept
[their earlier output](benchy-x1c.md#shared-edges-in-bridge-candidates).

## Centred XY sections and seam contours

### Coordinate frames

The first projection after [slice closing](../crates/slicer/src/stages.rs)
used the mesh authoring origin. A box spanning ±1.0005 mm exposes the
issue. Rounding ties away from zero gave it a different width after
moving the vertices 2 mm in X and compensating in the instance offset.
`SectionXY::Centered` removes the entire mesh centre, in integer 10 nm
units, before closing and projecting. Subtracting only the fractional
micrometre still lets the sign of a tie change. This choice follows
the [centred XY transform](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/TriangleMeshSlicer.cpp#L195-L225)
on the detailed branch of imported Bambu profiles. Direct XY remains
the default elsewhere. The plane-side choice and Z transform stay
independent.

A [placement](../crates/slicer/src/lib.rs) carries the original translation
and the section frame. Mesh cuts and the original STL use the former.
The assembly, layout, transfer tests and independent reader use one
rounded translation after adding the origin back. Only visibility
queries convert seam candidates to mesh coordinates. The [translation
tests](../crates/slicer/tests/classic.rs) check half-micrometre ties,
a sub-micrometre instance edit, moved deposits, and cache restoration
when switching the frame back. Changing frames reuses raw mesh cuts.
Moving a part reuses its local geometry and alignment.

### What changes the aligned seams

The [fitter](../crates/slicer/src/resolution.rs) exposes the ends of the
fitted external arcs as a separate projection. [Seam contours](../crates/slicer/src/overhang/seams.rs)
also reads the transitions in support. It applies [Studio's segment
simplification](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ArcFitter.cpp#L97-L148)
between those boundaries. A complete one-to-one loop uses the native
samples. A merged vertex or ambiguous loop uses the object grid.
Winding, containment and crossing checks still apply to the selected
vertices. Printable chords are checked independently. This matters at
a 1 mm concave quarter circle between tangent lines. At 12 µm resolution
the undivided simplifier removes both endpoints of the fitted arc.
The split retains them and changes which vertices define the angle
over a 0.4 mm arm.

The [seam candidates](../crates/slicer/src/seam/candidates.rs) also
measure long edges for midpoint insertion after converting each end
to single precision. At 0.42 mm width the edge from (−30, −30) to
(−29.884, −29.304) mm falls just below the limit. Measuring its
integer delta first gave the opposite decision.

On the matched Benchy, a separate local adapter using the tagged
visibility routines agreed with Rust on 15,982 reduced triangles,
30,000 sample positions and normals, and all 30,000 occlusion counts.
An independent replay with four sets of input contours agreed on
2,996 local winners and all 82 chain seeds. These checks cover
the supplied inputs. The Studio listing does not expose its internal
scores. Repeating closing and shared path endpoints in that replay
did not change the winners on layers 76–116. The final candidate
produced 41,700 seam candidates and 20 chains. The [layer comparison](benchy-x1c.md#centred-xy-sections-and-seam-contours)
shows where the openings still differ.

### Floating classification before projection

One intermediate build lost the floating classification on layer
189. Two patches of the preceding sparse region survived the internal
bridge cut and rim subtraction in a 10 nm replay. They measured
14.247 and 16.913 µm². Both had vanished after first rounding that
boundary. [Sparse contact](../crates/slicer/src/solid/contact.rs)
reconstructs the selected shell components and checks their projected
outlines including holes against the pre-bridge selection. It falls
back to the ordered subtraction for partial components, air groups
and changed ownership. No printed paths or bridge history use the
reconstructed mask. On that layer the shell difference dropped from
64.42 mm² in the intermediate build to 0.047 mm². The two-layer
regression flips contact with a 0.4 µm edit and checks that printed
sparse and rim fingerprints survive the edit and undo.

### Results on 100 parts

The previous build `f3bda724cf32` reproduced all 98 earlier reference
hashes and results. The two new controls used frozen manifest
`0a749598f220`. Both builds accepted the same 61 parts and blocked the
same 39. The junction reported nine unsupported bridge moves instead
of eleven. The other 38 diagnostics matched. Every blocked case is
excluded from both columns.

| Sum of paired errors | Previous | Candidate | Parts improved | Parts worse |
| --- | ---: | ---: | ---: | ---: |
| Footprint, mm² | 4,467.235 | 4,529.233 | 34 | 20 |
| Bridge footprint, mm² | 2,394.488 | 2,446.864 | 14 | 14 |
| Extruding path by layer, mm | 3,421.284 | 3,617.551 | 24 | 30 |
| Filament by layer, mm | 128.846 | 135.086 | 23 | 31 |
| Travel by layer, mm | 29,223.424 | 23,622.990 | 32 | 22 |
| Retraction pairs by layer | 1,360 | 1,332 | 16 | 13 |

On the rounded part the alternating short and long transfers now
fall on the same physical layers as Studio. Absolute layer travel
error fell from 4,118.110 to 26.994 mm. Net travel error changed
from −8.218 to −17.603 mm. The stepped rib's footprint error
increased from 2.805 to 55.167 mm², mostly on bridge layers 15 and
24. The latter changed heading from 147.073° to 151.463°. The latch
grew from 61.265 to 97.313 mm², including changed sparse returns on
layers 38 and 100. The unseen leaning bezel improved from 9.822 to
8.404 mm². The lobed seal worsened from 30.619 to 30.853 mm².

Both independent readers verified all 124 listings, including the
two Benchy routes. Across 4,528 accepted control layers the candidate
`539737b0d4a6` produced 2,999,332 deposits and 32,802 pairs. All 20,083
bridge moves passed the landing check.

## Short links within a top pass

Studio [groups the ordered top strokes](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ExtrusionEntity.hpp#L671-L724)
and [runs their links at the feature feed](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp#L6785-L6811).
For zero gap compensation the connecting leg is straight. Test the final
adjacent strokes, since a gap fill inserted during routing can separate
two neighbours from the original sweep. A same-pass link is independent
of the infill retraction setting. The centreline remains travel with
zero deposited volume. A reverse wipe across the link still requires
the separate bead coverage proof.

**Slices** shows the direct links in **Transfers** and the threshold
exceptions in **Retract gaps**. Only indices of direct links feed
**Speed**. Editing the top speed reuses the placements, gap decisions
and transfers. The tests cover the inclusive distance limit, pass
boundaries, inserted tracks, forced lifts, the infill toggle, rate edits,
replay and cache restoration. The [listing tests](../scripts/test_top_links.py)
also mutate the declared links, motion and feed. Plans from before this
change retain their original validation.

### Results on 102 parts

The 100 previous input and reference pairs reproduced the previous
candidate's comparison results as the new baseline. Two further Studio
references were frozen before comparison, with manifest SHA-256
`582bbe0c3110d42a972a7a317cf12b37a712b4abb7ba19315cb3ecb7f710a746`.
Baseline `539737b0d4a6` and candidate `be16ae7879d1` both passed 63
parts and stopped on the same 39 with identical diagnostics.

| Metric across the 63 accepted parts | Before | After | Improved | Worsened |
| --- | ---: | ---: | ---: | ---: |
| Footprint difference, mm² | 4,530.841 | 4,530.841 | 0 | 0 |
| Bridge footprint difference, mm² | 2,447.722 | 2,447.722 | 0 | 0 |
| Absolute layer extrusion error, mm | 3,618.936 | 3,618.936 | 0 | 0 |
| Absolute layer filament error, mm | 135.126 | 135.126 | 0 | 0 |
| Absolute layer travel error, mm | 23,663.144 | 23,607.767 | 18 | 6 |
| Absolute layer pair error | 1,337 | 1,291 | 22 | 2 |

The largest increase in absolute layer travel error was 17.621 mm on
the holder. The posts and tolerance pieces each added one pair of
absolute error. Both independent readers accepted all 128 listings,
including both [Benchy routes](benchy-x1c.md#short-links-within-a-top-pass).
The candidate made 11,988 top links and 32,849 retraction pairs on
4,563 control layers. The deposit comparison agreed on 3,002,658
deposited moves, and all 20,342 bridge moves passed the landing check.

The new dogleg shelf has 64 short links on layer 12 and 21 on layer
19 in both listings. On the rotated notched window both listings have
96 top strokes on layer 16. Studio has 91 short top links and we have
90. Two extra gap fills split one short and one long transfer in our
listing. The difference comes from the order and presence of deposited
paths before the link test. The gap fills are 0.128 and 0.154 mm wide.

## Sampling the expanded bridge boundary

[PrintObject.cpp](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3504-L3573)
clips the sparse guides to the inset of the classified fill. It
also grows each candidate, intersects it with the deep fill and
keeps only components over unsupported material. The [angle vote](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3177-L3259)
walks the resulting contours at working precision. Our vote rounded
both the boundary used to clip the guides and the sample contours
to 1 µm before converting them back to 10 nm units.

**Bridge areas** now pairs the two inputs to the nearest-guide query.
The expanded component must project exactly onto the selected island
and its holes. The guides must have a verified lattice walk and a
complete Classic boundary. If either operand is unavailable, the vote
keeps the existing object-grid sampling and its original guide index.
**Classic fill** has a current-layer dependency into automatic direction
with a sparse lattice. The [boundary check](../crates/slicer/src/bridge/expansion/bank.rs)
requires unique projected vertices, all rings and all original corners
in order. A split must stay within the rounding cell of the original
projected edge and progress along it. Restoring a corner must also
preserve every boundary under a positive-winding union.

Only the angle search uses those restored vertices. The material
masks, anchor checks and landing tests still use their own inputs.
A forced angle skips the vote. The layer inspector reports the number
of samples paired with a verified 10 nm boundary.
The block test switches to a fixed angle, changes density and restores
the original settings. The original guide and area keys both hit on undo.

### Independent controls

- Two opposing horizontal guides meet a stepped bank. The step at
  1,000.27 µm leaves one endpoint 999.83 µm from the probe, closer
  than the other guide at 1,000 µm. Rounding just the bank makes the
  distance 1,000.10 µm. The three-probe vote in the tagged clipper
  and in Rust changes from 30° to 90°.
- A square with 199,999 working units per side has one sample before
  closing the walk. The same coordinates projected to 2 mm give six.
  The difference follows Studio's strict interval test and omission
  of the closing edge.
- On layer 24 of the stepped rib the lower sparse chains agree after
  translating the two section frames. The clipped endpoint moves by
  2.10 µm. Just one of the 41 samples switches guides. A separate
  replay recovered 147.073171° only when it preserved both the
  boundary and the sample precision. Replacing the complete partition
  with the unsplit wall polygon changes the count to 45, losing the
  split points that the walk needs.

### A partial projection changes the nearest guide

The first trial used the expanded contour wherever it survived, even
with an unmatched guide boundary. On layer 16 of the junction this
kept all 307 samples and 331 clipped segments, but changed the heading
from 7.136° to 6.873°. Replaying Studio's sampling and angle calculation
on those inputs with the same edge order reproduces both angles. With
Studio's clipper order they become 7.080° and 6.819°. The archived
listing gives approximately 10.539°. The upstream shape and ordering
are still unresolved.

The partial change introduced two new unsupported endpoints at an
opening in the bridge mask. Their contact gaps were 0.242 and
0.203 mm. The independent layer alignment places the same endpoints
at essentially the same distances from the Studio support. Requiring
both sides of the query to qualify prevents these two new misses.
It preserves the original nine warnings on external bridges, so this
part still fails. No landing tolerance or direction threshold changed.

### Results on 104 parts

The 102 previous parts use their archived listings. The new
switchback roof and terraced court were frozen in a separate
manifest with SHA-256
`1cfacb4421f8162056e495c24935b5b4534a75599a2ca488aa64213d1822013e`.
Studio shows bridge moves crossing sparse infill from the preceding
physical layer on all five bridge layers.

Against baseline `be16ae7879d1`, the paired build `09015d86c98a`
preserved every outcome and warning count. The 64 accepted previews
match the intermediate trial `2258c4f68c52` byte for byte. Of those,
62 also match the baseline. The two changed listings are the stepped
rib and the offset neck. All 40 blocked inputs remain in the comparison.

| Metric across the 64 accepted parts | Before | After |
| --- | ---: | ---: |
| Footprint difference, mm² | 4,677.032 | 4,641.339 |
| Bridge footprint difference, mm² | 2,539.487 | 2,499.734 |
| Absolute layer extrusion error, mm | 3,628.447 | 3,619.804 |
| Absolute layer filament error, mm | 135.671 | 135.270 |
| Absolute layer travel error, mm | 23,725.926 | 23,712.478 |
| Absolute layer pair error | 1,300 | 1,298 |

The paired branch handled 2,077 of 6,095 automatic direction samples
on 42 layers in 36 parts. The stepped rib's differing footprint fell
from 55.167 to 26.642 mm². The offset neck dropped from 73.034 to
65.867 mm². Net travel on the rib went from 0.469 mm shorter than
Studio to 12.951 mm longer, despite lower absolute errors by layer.

The stepped rib's layer 24 now has 71 bridge moves totalling
321.235 mm against 71 and 321.254 mm in Studio. Its planned
147.073° heading compares with 147.0736° on the longest Studio
move. The previous heading was 151.463°. Layer 15 still gives 138
moves against 125. A small shift in the earlier projected seed
changes whether an edge survives the opening. The cleanup threshold
is unchanged.

On the offset neck the longest move on layer 26 changed from
174.908° to 173.333° against 171.817° in Studio. On the new terraced
court it remains 7.143° against 2.728° on layer 26. The court's
footprint differs by 146.192 mm² overall and 91.765 mm² within
bridges. Both builds rejected the switchback roof with one
unsupported bridge. [Benchy](benchy-x1c.md#sampling-the-expanded-bridge-boundary)
retained the same 240 layers and both preview hashes.

Both independent readers verified all 130 listings across both builds
of the 64 accepted controls and both current Benchy routes. The paired
build produced 3,006,933 deposits and 32,970 retraction pairs on
4,593 control layers. All 20,722 bridge moves passed the landing check.
On both Benchy routes a shutdown template edit reused the bridge areas,
wall bands, seam contours and ordering on all 240 layers, along with
the complete transfer plan.

## Native seam contours and directed bridge groups

The [matched listing](benchy-x1c.md#native-seam-contours-and-directed-bridge-groups)
keeps the previous machine profile, routing policies and reference
digest. The comparison uses `09015d86c98a` as the earlier binary and
`325e9e062751` as the current one. These are local SHA-256 prefixes
for the comparison executables.

### Working coordinates and first-layer compensation

For an unrotated volume, [ModelVolume](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Model.cpp#L3527-L3545)
translates the vertices by a single-precision vector and stores the
volume shift in double precision. The translated extrema can have
different magnitudes. [PrintObject](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L83-L99)
uses their transformed bounds. The [mesh cut](../crates/mesh/src/slice.rs)
truncates the centre in grid units, applies the residual translation
to the scaled float endpoints, interpolates, then restores the integer
offset. The visibility query shares the same native origin.

The centred public projection rounds its own origin to the nearest
tick. Truncating there would change the width of a 2.001 mm box when
the author shifts its vertices by ±1.3 mm. The fitters receive the
remaining local offset. Tests cover mirrored float extrema, exact
grid centres and the half-micrometre ties at 0, ±1.3 and ±2 mm.
Placement still happens downstream. Switching XY frames reuses the
mesh cuts and visibility field.

[Footprint](../crates/slicer/src/footprint.rs) applies Classic compensation
to the closed section before projecting it. The first-layer stage
reads the correction distance, effective width and bead geometry.
A 0.45 µm wall edit leaves both public outlines unchanged. The second
wall centre moves from 602 to 603 µm on an upper layer and from 702
to 703 µm with a 100 µm bed inset. The top mask stays cached. Editing
only the inset computes one footprint and one layer of walls. Undo
restores the original result. Slices compares the producer digest
and displays the projected rings. The coarse fallback still rounds
each sample before removing collinear runs.

### Seam candidates and printable geometry

[Support crossings](../crates/slicer/src/overhang/seams/sections.rs)
intersect the original external wall with the two extreme masks of
the previous material outline before fitting each affected section.
For a 0.42 mm wall and 0.4 mm nozzle the offsets are −169 and +200 µm.
Tests cover a hole, both windings, and cuts that meet or round to a
vertex. The [seam contour](../crates/slicer/src/resolution.rs) retains
the arc endpoints of unaffected loops. Slices displays the crossing
markers separately from the wall path.

The candidate stage uses unambiguous original coordinates for turns,
midpoints and support distances. Ambiguous correspondences retain
the object-grid fallback. A 0.4 µm edit to the lower support recomputes
the affected openings above it even when the displayed walls are equal.
The object-wide alignment still projects its targets onto validated
printable chords. The six starts on Benchy layers 108–113 agree with
the listing to within 1 µm on each axis.

The rounded control exposed a false success in testing these changes
individually. Three edges measured 0.399844 mm on the fine contour
and 0.400478 mm after rounding. The 0.4 mm angle arm therefore chose
a different neighbour. Without the volume transform, using fine
coordinates moved the opening across the part for a 128-layer chain.
Absolute layer travel error rose from 26.994 to 4,135.643 mm. Keeping
the first-layer section alone did not fix that. An independent replay
of the volume transform reproduced 499 of 508 long straight-wall
extrusion values, up from 452. The printed listing does not expose
Studio’s original transformed vertices.

### Narrow internal bands and bridge rows

The [narrow-band skeleton](../crates/slicer/src/solid/bands/skeleton.rs)
follows Studio’s `restore_central` across a level or short descending
shoulder in a region with zero beads. The pinned replay on a layer 2
solid agreed on 55 central edges and six promotions. A short transition
from one bead to zero and back can dissolve only if every central
arm returns. An unpaired peak or open tip stays protected. Tests
include a three-arm fork, an isolated peak and short narrow waists.

[Through-span voting](../crates/slicer/src/bridge/candidates/air/through.rs)
clips the opened bottom and its complement separately against the
Classic fill. A direction requires a complete island, two surviving
banks, the matching public body and shores, and two opposing free
edges. The source remains available independently of sparse density
and connection settings. Other shapes keep the existing direction
search. The full bearing rounds once before the split into direction
and sweep. A half-turn can otherwise reverse the starting corner.
The pinned replay of the four through-spans gave 89.999°, 3.179°,
176.821° and 90° in layer order.

[Row generation](../crates/slicer/src/bridge/raster.rs) follows the
[Studio fill groups](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L458-L471)
in descending directed angle within each role. For external groups
with full contours it subtracts earlier masks with a 0.1 µm margin
before fitting rows. Each subsequent subtraction uses the original
awarded contours. Equal bearings do not clip each other. Internal
and external passes still have separate ownership and routing stages.
The coarse support mask, landing checks and deviation limits are
unchanged.

A 2.26205 mm rectangular face beside an earlier group exposes the
spacing threshold. With 0.377 mm nominal pitch, subtracting ten ticks
changes the fitted pitch from 0.37700 to 0.45238 mm. An eleven-tick
gap leaves it unchanged. The layer 2 replay for the seven vertical
strokes changed pitch from 0.40385 to 0.38876 mm. This comparison
uses the actual printed rows for acceptance. The isolated replay
only locates the cause.

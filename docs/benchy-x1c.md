# 3DBenchy on the X1 Carbon

The same upright, unscaled 225,706-triangle STL was sliced here and with
Bambu Studio 02.09.02.62 using its [command line](https://github.com/bambulab/BambuStudio/wiki/Command-Line-Usage).
Both runs used the installed X1 Carbon 0.4 mm nozzle, 0.20 mm Standard and
Bambu PLA Basic presets, textured PEI, two classic walls, 15% sparse infill,
five top layers and three bottom layers. Both produced 240 layers ending at
48 mm. The Y midpoint of deposited endpoints is now 126 mm in both files.

## Local G-code export

The [desktop and CLI exporter](../README.md#local-x1-carbon-g-code-export)
produce a standalone X1C `.gcode` file. Bambu Studio 02.09.02.62 on
macOS opened the earlier direct-travel file in Preview. It displayed the hull, cabin,
roof, chimney and front purge lines, with the layer slider spanning 1 at
0.20 mm to 240 at 48.00 mm.

### Studio bridge generation

The baseline is `cd782d1`. Both slicer revisions used the same STL and
the matched Studio listing with aligned seams, 15% Rectilinear at 0°,
15% overlap and Auto lift. The comparison uses the [deposited geometry
metric](#deposited-geometry) on all 240 layers. Each area is summed over
physical layers. The bridge role combines internal and open-air spans.

| Model body | Before | Bridge port | Studio 02.09.02.62 |
| --- | ---: | ---: | ---: |
| Bridge footprint overlap with Studio | 47.91% | 68.86% | 100% |
| Bridge area in one listing only | 1,366.83 mm² | 682.22 mm² | 0 mm² |
| All-role overlap with Studio | 95.77% | 96.33% | 100% |
| All-role area in one listing only | 2,055.16 mm² | 1,774.09 mm² | 0 mm² |
| Bridge filament | 213.32 mm | 196.44 mm | 226.35 mm |
| Bridge extrusion distance | 4,697.37 mm | 4,351.20 mm | 4,923.82 mm |
| Bridge extrusion moves | 624 | 2,618 | 1,498 |
| Model filament | 3,821.93 mm | 3,794.43 mm | 3,861.36 mm |
| Travel | 28,086.06 mm | 28,154.48 mm | 28,730.06 mm |
| Retraction pairs | 1,972 | 1,973 | 2,199 |

Shared bridge area increased from 1,257.38 to 1,508.84 mm². The new
listing covers 236.42 mm² of bridge area absent from Studio and misses
445.80 mm² that Studio marks as bridges. Some of these locations have
ordinary infill or a shell in the other file. This explains why the
bridge mismatch can shrink more than the total mismatch.

- On layer 39, the lower infill guides favour horizontal rows, matching
  Studio’s main direction. The footprint overlap increased from 71.20%
  to 75.25%. Different row spacing and boundaries still account for
  173.68 mm² of one-sided bridge area on this layer. Layer 71 increased
  from zero overlap to 70.72%.
- Layers 20, 30, 70 and 89 have Studio bridge paths and no corresponding
  local candidates. Together they account for 168.46 mm² of the missing
  bridge area. Layers 190 and 194 have bridge paths only here. Compare
  the reinforced solid regions and the unsupported-area filter first.
  Changing the row angle cannot create a missing candidate.
- Layer 2 accounts for 1,803 local bridge extrusion moves versus 459 in
  Studio over similar distances (749.11 and 743.66 mm). The turn vertices
  count as moves. The footprint overlap there is 94.93%.

The [bridge stages](../README.md#bridges) port the anchor search, surface
expansion and fitted rectilinear paths to the local micrometre kernel.
The external expansion uses connected growth fronts. Internal masks
stay over preceding sparse fill, and unsupported contour turns split
into separate strokes. These choices and the upstream shell partitions
can give different boundaries and path order from Studio.

To inspect the candidate and path counts, run the
[reference comparison](../README.md#comparing-a-reference-slice) with
`SLICER_COMPARE_GEOMETRY=1` and layer numbers such as `20 29 30 39 70 71 89
184 189 190 193 194`. The output includes `ours.bridge_checks.candidates`
and `ours.bridge_checks.spans`. Directions are in degrees and fitted widths
are in micrometres. The candidate list shows the preceding guide chain count.

The offline X1C export passed the existing gates. Comparing the saved
listing again reproduced the area, filament, travel and retraction totals.
All 2,618 bridge moves passed the landing check. The independent island
reader found no detached layers and a maximum reach of 1.456 mm.
The retraction audit matched 1,973 wipes, 1,658 sloped lifts and 315
spiral lifts. Replay still has 440 opaque vendor command effects. This
revision has not been printed.

### Deposited geometry

The [footprint comparison](../crates/slicer/src/replay/coverage.rs) uses
the whole-island export at `1621da8` and the matched Studio listing below.
Both use aligned seams, 15% Rectilinear at 0°, 15% overlap and Auto lift.
[Replaying both listings and slicing from STL](../README.md#comparing-a-reference-slice)
gave identical geometry reports across all 240 layers.

| Nominal XY coverage | Shared mm² | Only ours mm² | Only Studio mm² | Intersection / union |
|---|---:|---:|---:|---:|
| All features combined | 46,495.46 | 754.44 | 1,300.72 | 95.77% |
| Outer wall | 13,603.06 | 96.98 | 75.33 | 98.75% |
| Inner wall | 12,939.23 | 648.69 | 452.11 | 92.16% |
| Overhang wall | 77.78 | 1.21 | 19.63 | 78.87% |
| Sparse infill | 7,164.95 | 457.83 | 344.02 | 89.94% |
| Gap infill | 3,131.70 | 135.62 | 290.14 | 88.03% |
| Bridge | 1,257.38 | 669.57 | 697.26 | 47.91% |
| Internal solid infill | 3,290.85 | 518.17 | 2,969.80 | 48.55% |
| Floating vertical shell | 1,437.12 | 2,341.03 | 660.73 | 32.38% |
| Bottom surface | 185.79 | 927.90 | 6.18 | 16.59% |
| Top surface | 933.50 | 430.93 | 1,218.47 | 36.14% |

Each combined footprint unions the strokes on one layer before comparison.
The table sums areas across the stack. A point can belong to several roles.
Of the shared area, 4,620.96 mm² has no common role. For example, layer 3
has 99.49% combined overlap, yet 474.29 mm² is covered under different
labels, primarily bottom surface here and internal solid infill in Studio.

Layer 39 at Z 7.8 mm has the largest absolute difference, 126.60 mm²
only here and 73.03 mm² only in Studio. The bridge footprints differ by
219.10 mm² on that layer alone. Layer 29 at Z 5.8 mm has the lowest
combined overlap at 69.88%. Together these two layers account for 17.12%
of the combined one-sided area across the model. Total commanded filament
for moving model deposits was 3,821.928 mm here and 3,861.360 mm in Studio.

On layers 29 and 39 our bridge strokes run at 45°. Horizontal strokes
account for over 96% of Studio's bridge length on each. Forcing horizontal
bridges with `SLICER_COMPARE_BRIDGE_X=1` increased the one-sided area on
layer 39 from 199.62 to 215.43 mm² and reduced whole-model overlap from
95.77% to 95.65%. Matching the dominant angle alone leaves differences
in the regions each slicer bridges and where it places the lines.

The comparison is an optional read-only pipeline. Each listing replays
modal G-code into a stack of tagged strokes and separate usage totals.
Per-layer sweeps depend on XY geometry, width and feature. Reversing or
reordering straight strokes and changing positive E reuse their geometry.
The engine pairs equal physical schedules and clips each requested layer
independently. Neither listing feeds a slicing or routing decision.

The replay uses round caps, integer micrometres and a nominal 1 µm chord
tolerance for XY arcs. It excludes travel, wipes, stationary primes and
custom procedures. The footprints describe commanded paths and tagged
widths. Actual bead shape, flow and adhesion can differ. A separate
Shapely buffer and union check also measured 95.77% overall overlap.
The largest layer-level discrepancy between the two measurements was
0.13 percentage points. Self-comparison and the routing-only control
both had zero one-sided area across every layer and feature.

### Whole-island routing

The [local route search](../crates/slicer/src/planning/islands.rs) now
offers complete island visits alongside the previous endpoint choices.
The [plate selector](../crates/slicer/src/planning/routes.rs) still sees
only directed endpoints, internal XY cost, relative placement and the
schedule. There are no model coordinates, layer numbers or Studio travel
targets in the optimizer.

The baseline is the Classic port below. Both local slices used the same
X1C presets and model as the matched Studio 02.09.02.62 listing, with
aligned seams, 15% Rectilinear at 0°, 15% overlap and Auto lift. The
comparison covers travel between moving model deposits, including
wipes and lifts. It excludes approach, parking and vendor procedures.

| Model measurement | Classic before | Whole islands | Studio |
|---|---:|---:|---:|
| Travel | 29,871.411 mm | 28,086.057 mm | 28,730.056 mm |
| Direct XY gaps | 22,453.919 mm | 20,899.824 mm | 21,721.902 mm |
| Layer changes including lifts | 5,296.216 mm | 4,236.860 mm | 6,365.828 mm |
| Same-layer wall to wall | 4,614.346 mm | 4,034.354 mm | 3,002.449 mm |
| Other same-layer travel | 19,960.849 mm | 19,814.843 mm | 19,361.779 mm |
| XY gaps over 10 mm | 893 | 831 | 854 |
| Retraction pairs | 1,980 | 1,972 | 2,199 |
| Spiral lifts | 341 | 333 | 289 |
| Filament in moving deposits | 3,821.93 mm | 3,821.93 mm | 3,861.36 mm |

Travel fell by 1,785.355 mm, finishing 643.999 mm below Studio. About
59% of the saving came from layer changes. The selector chose whole
islands on 66 of 240 visits. In **Slices → Select routes**, inspect
layers 130 and 131. Finishing on the island near the next entry reduced
the direct XY return from 32.244 to 1.100 mm. The actual transfer
including the wipe and lift fell from 43.47 to 10.31 mm.

The total still hides differences by region. For destination layers
1–152 the new listing travels 1,534.0 mm less than Studio. On 153–201
it travels 779.6 mm more, and on 202–240 it travels 110.4 mm more.
The local model time estimate fell by 5.23 s. All differences use
unrounded measurements.

The [independent reader](../scripts/check-x1c-islands.py) compared all
99,535 moving deposits against the preceding Classic export using
`--same-deposits`. Their coordinates, widths, feature labels, multiplicity
and wall winding matched layer by layer. It found no detached layers
or cantilever violations. The [retraction reader](../scripts/check-x1c-retractions.py)
verified 1,972 pairs and 388 skips. The desktop and CLI exports matched
byte for byte. All 133,636 executable lines matched the inspection
listing. Replay reported zero errors and 440 opaque firmware effects.
This was an offline comparison.

### Classic perimeter gaps and narrow walls

The [Classic stages](../crates/slicer/src/classic.rs) follow Studio
02.09.02.62's [perimeter offsets](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PerimeterGenerator.cpp#L859),
[medial axis](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Geometry/MedialAxis.cpp)
and [width grouping](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/VariableWidth.cpp).
The baseline is `68160fe`. All three listings use aligned seams, 15%
Rectilinear at 0°, 15% overlap and Auto lift. The X1C profile uses
250 mm/s gap infill, a zero length filter and thin wall detection off.
The [thin wall tests](../crates/slicer/tests/classic.rs) exercise the
optional single tracks separately. Travel includes wipes and lifts
between the first and last moving model deposits.

| Model measurement | Before | Classic | Studio |
|---|---:|---:|---:|
| Travel | 29.034 m | 29.871 m | 28.730 m |
| Direct XY gaps | 22.327 m | 22.454 m | 21.722 m |
| Gaps between extrusion runs | 5,234 | 5,593 | 5,625 |
| Retraction pairs | 1,866 | 1,980 | 2,199 |
| Spiral lifts | 346 | 341 | 289 |
| Filament in moving deposits | 3,745.93 mm | 3,821.93 mm | 3,861.36 mm |
| Gap infill path length | 0 m | 7.053 m | 7.816 m |
| Gap infill filament | 0 mm | 231.36 mm | 241.15 mm |
| Runs starting with gap infill | 0 | 985 | 1,579 |

The filament shortfall fell from 115.43 to 39.43 mm. Some gap paths
replace other walls and fill, so the net increase is only 76.00 mm.
In `compare_x1c`, `SLICER_COMPARE_NO_CLASSIC=1` reproduced every executable
command from the baseline. Keeping Classic offsets and setting
`SLICER_COMPARE_NO_GAP_FILL=1` gave 29.286 m of travel and 3,728.90 mm
of filament. Of the 0.838 m travel increase, 0.252 m came with the
offset and fill area changes and 0.586 m with gap fill and its downstream
effects. Values are rounded independently.

| Travel by destination layer | Before | Classic | Studio | Classic minus Studio |
|---|---:|---:|---:|---:|
| 1–152 | 22.969 m | 23.972 m | 23.971 m | +0.001 m |
| 153–201 | 5.049 m | 5.059 m | 4.043 m | +1.015 m |
| 202–240 | 1.015 m | 0.841 m | 0.716 m | +0.125 m |

The earlier travel saving on layers 1–152 offset most of the excess
above them. Those lower layers now come within 1 mm of Studio in
aggregate. Layers 153–201 account for 89% of the remaining 1.141 m.
Across the model, same-layer wall-to-wall moves add 1.612 m, other
same-layer moves add 0.599 m and layer changes save 1.070 m.

The chimney matches Studio's count of runs by starting feature on all
38 layers from 202 through 239. Layers 202–213 have two outer loops
and a gap ring, 214–225 have four loops, and 226–239 have four loops
and a gap ring. In **Slices**, inspect **Gap axes** on layer
203 for a 0.603 mm ring and layer 230 for widths from 0.408 to 0.432 mm.
On the top layer 240, Studio uses two outer loops and a mixture of
gap and top fill. Here four loops and a gap ring remain.

Matching counts do not imply matching coordinates. The local
[axis tracer](../crates/slicer/src/classic/axis.rs) rounds to micrometres
and preserves junction degrees while pruning short spurs to keep rings
intact. The planner routes each connected width sequence together.
Studio can order open width runs separately and used 795 gap infill
arcs. The local output uses straight segments.

The desktop and CLI exports matched byte for byte. All 133,909 executable
lines matched the inspection listing. The [retraction reader](../scripts/check-x1c-retractions.py)
verified 1,980 pairs and 389 skips. The [island reader](../scripts/check-x1c-islands.py)
checked 99,535 moving deposits across 240 layers and reported no detached
layers or cantilever violations. The encoded peak flow was 21 mm³/s.
Replay reported zero errors and 440 opaque firmware effects. These are
offline checks only.

#### Narrow wall comparison

The [six-rib fixture](../crates/slicer/tests/classic.rs) has a 1.2 mm
base and six ribs 3 mm tall. Studio and the local slicer both omitted
the 0.30 mm rib with detection off. The local geometry check correctly
flagged the missing island on layers 7–21 and blocked the checked
listing. That comparison uses the diagnostic paths from `compare_x1c`.
With `SLICER_COMPARE_THIN_WALLS=1` and Studio's `detect_thin_wall=1`,
both slicers produced all six ribs. The widths below are in millimetres,
rounded to the nearest micrometre.

| Rib width × length | Detection off | Detection on |
|---|---|---|
| 0.30 × 8 | No path | Single 0.343 track |
| 0.55 × 5 | Narrow 0.379 loop | Single 0.593 track |
| 0.55 × 20 | Regular 0.420 loop | Single 0.593 track |
| 1.40 × 20 | Outer loop and 0.631 gap | Same |
| 1.60 × 20 | Outer and inner loops | Same |
| 2.00 × 20 | Both loops and 0.432 gap | Same |

On layer 12, matching segments by role in either direction gave 30
matches with detection off and 25 with it on. Every X and Y endpoint
coordinate was within 0.001 mm of Studio. Visit order differed.

### Infill retraction inside covered regions

The [retraction stages](../crates/slicer/src/retraction.rs) now use the
immediately adjacent slices to find internal regions. A travel between
fill paths can qualify even when the layer has no sparse strokes.
The port follows Studio's [surface classification](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp),
[retraction decision](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp)
and [perimeter tests](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode/RetractWhenCrossingPerimeters.cpp).

The baseline is `a3a92a1`. Both local runs and the matching Studio
02.09.02.62 listing used aligned seams, 15% Rectilinear at 0°, 15%
overlap and Auto lift. The local 0.4 mm Z window for Auto lift is
unchanged. Measurements cover travel between the first and last model
deposits, including wipes and lifts.

| Model measurement | Before | Broader eligibility | Studio |
|---|---:|---:|---:|
| Travel | 29.945 m | 29.034 m | 28.730 m |
| Direct XY gaps | 22.327 m | 22.327 m | 21.722 m |
| Travel beyond direct XY | 7.618 m | 6.707 m | 7.008 m |
| Gaps between extrusion runs | 5,234 | 5,234 | 5,625 |
| Retraction pairs with reduction disabled | 2,171 | 2,171 | 2,544 |
| Pairs skipped by the policy | 16 | 305 | 345 |
| Skips involving a role other than sparse infill | 0 | 292 | 331 |
| Skips over 10 mm | 0 | 93 | 79 |
| Remaining retraction pairs | 2,155 | 1,866 | 2,199 |
| Same-layer spiral lifts | 145 | 107 | 50 |
| Filament in moving deposits | 3,745.93 mm | 3,745.93 mm | 3,861.36 mm |

Travel fell by 0.911 m, closing 75.0% of the previous difference. The
remaining 0.304 m is the sum of 0.605 m more direct XY and 0.301 m less
additional motion. The local model time estimate fell by 40.6 seconds.
Layer 4 went from 34 same-layer spiral lifts to 2. Studio had none there.
All three runs also had 239 layer-change spirals.

To isolate the policy, compare each slicer with itself using
`SLICER_COMPARE_NO_REDUCTION=1` here and `reduce_infill_retraction_mode=Disabled`
in Studio. Each pair of listings had identical deposition paths and gap
endpoints. Travel with reduction disabled measured 29.994 m here and
29.463 m in Studio. The new policy saved 0.960 m here and Studio's saved
0.733 m. Studio starts with 373 more retraction pairs and skips 40 more,
which explains the 333-pair difference. The two slicers generate different
paths, so their skip counts cannot establish agreement on individual moves.

In **Slices**, **Infill crossings** found 3,330 directed fill gaps. Of
these, 556 started outside the mask and 430 touched a boundary or wall.
Of the 2,344 clear gaps, **Infill links** counted 1,776 below the usual
1 mm threshold and kept retraction on 263 with sustained proximity to a
boundary within 0.45 mm. Of the 305 skips, 301 were new. Twelve old sparse
skips now retract. The longest eligible move measured 32.849 mm.

The local checks use integer micrometre boundaries, closed wall centerlines
including seam openings, and floating-point sample positions. Studio's
submicrometre clipping tolerance falls below our grid resolution. The
existing material policy still limits automatic reduction for unspecified
metal stickiness to Bambu PLA profiles. These details can affect other
models and materials.

The [comparison example](../README.md#comparing-a-reference-slice) with
`SLICER_COMPARE_CACHE=1` reused all 240 layers of **Internal regions**,
**Infill crossings** and **Infill links** on both a warm repeat and a
shutdown-only edit. The [retraction reader](../scripts/check-x1c-retractions.py)
verified every skip and all 1,866 wipe and retraction pairs. The
[island reader](../scripts/check-x1c-islands.py) verified all 110,974
moving deposits against the baseline and found no detached layers.
Desktop and CLI exports matched byte for byte. Replay reported zero
errors and 440 opaque firmware effects. These checks were offline.

### Solid infill continuity

The [continuity stage](../crates/slicer/src/solid/continuity.rs) reduced
5,176 generated strokes to 1,357 chains before seam trimming. The baseline
is `f4beb0f`. Both local slices used aligned seams, Shorter travel, Auto
lift, narrow solid detection and 15% Rectilinear at 0°. Studio is the same
matched 02.09.02.62 listing used below. Travel covers the model between
the first and last deposits, including wipes and lifts.

| Model measurement | Before | With continuity | Studio |
|---|---:|---:|---:|
| Travel | 31.437 m | 29.945 m | 28.730 m |
| Direct XY gaps | 23.847 m | 22.327 m | 21.722 m |
| Gaps between extrusion runs | 9,053 | 5,234 | 5,625 |
| Gaps under 1 mm in XY | 6,904 | 3,080 | 3,088 |
| Travel on those short gaps | 3.126 m | 1.585 m | 1.532 m |
| Gaps over 10 mm in XY | 896 | 905 | 854 |
| Retraction pairs | 2,149 | 2,155 | 2,199 |
| Spiral lifts | 385 | 384 | 289 |
| Filament in moving deposits | 3,747.99 mm | 3,745.93 mm | 3,861.36 mm |

Travel fell by 1.493 m, closing 55.1% of the previous difference. Short
gaps saved 1.541 m and all other gaps cost an extra 0.048 m. Our model
time estimate fell by 43.7 seconds. Of the remaining 1.215 m to Studio,
0.605 m is direct XY and 0.610 m is motion beyond that distance. Figures
are rounded independently.

In **Slices**, compare **Solid strokes** and **Solid continuity** on layer
19 for a narrow hull band (57 strokes to 2 chains) and layer 40 for a
covered raster (182 to 16). Layer 41 illustrates the tradeoff. It went
from 138 to 33, but the longest gap between internal solid runs grew
from 13.9 to 33.8 mm. Total travel including the approach rose by 14.2 mm.

The listings each have 594 runs starting with an internal solid infill
tag. Vertical shell starts still differ, with 1,022 here and 261 in
Studio. Studio also has 1,579 gap infill starts. Tags describe the first
deposit of each uninterrupted run and can cover different geometry.
Studio uses variable-width Arachne paths. The local generator fits one
width per strip and retains separate strokes when a turn or a single
centreline cannot pass the geometry checks.

Run the [comparison example](../README.md#comparing-a-reference-slice)
with `SLICER_COMPARE_CACHE=1`. The warm repeat and a shutdown-only edit
each reused all 240 layers of both solid stages. Independent readers
verified 110,974 moving deposits, 2,155 retraction pairs and 16 skipped
gaps. No layer was detached. Desktop and CLI exports matched byte for
byte. Replay reported zero errors and 440 unknown firmware effects.
These checks were offline.

### Route selection across visits

The [plate selector](../crates/slicer/src/planning/routes.rs) chose among
1,069 orders across 240 visits. It changed 183 visits from the fixed
endpoint baseline at `e5cb551`. For 79 visits it chose a longer internal
route to shorten the links between visits. Both local listings use
Shorter travel, aligned seams with a 0.060 mm gap, Auto lift and 15%
Rectilinear at 0°. The reference is the same Bambu Studio 02.09.02.62
listing used for milestone 6.

| Model measurement | Fixed endpoints (6E) | Selected routes | Studio |
|---|---:|---:|---:|
| Travel including wipes and lifts | 33.593 m | 31.437 m | 28.730 m |
| Direct XY gaps | 25.718 m | 23.847 m | 21.722 m |
| Same-layer wall-to-wall XY | 5.759 m | 4.575 m | 2.458 m |
| Wall-to-wall gaps over 10 mm | 266 | 217 | 99 |
| Layer-change XY | 2.848 m | 2.377 m | 3.898 m |
| Spiral lifts | 393 | 385 | 289 |
| Retraction pairs | 2,298 | 2,149 | 2,199 |
| Filament in moving deposits | 3,747.99 mm | 3,747.99 mm | 3,861.36 mm |

Model travel fell by 2.155 m (6.4%), closing 44.3% of the difference
to Studio. Our time estimate fell by 16.7 seconds. These distances
exclude startup, the approach from the purge line and final parking.
Figures are rounded independently.

On layer 182, the selected route starts at the nearby hole, prints its
two walls and then the enclosing contour pair. The approach from layer
181 fell from 24.714 mm to 1.785 mm. Between the four walls, direct XY
fell from 47.685 mm to 24.168 mm. Studio measured 24.176 mm between
walls on that layer. On layer 183, the chosen route spends 6.112 mm more
inside the visit than the cheapest local candidate.

| Contribution to the remaining 2.707 m | Selected routes minus Studio |
|---|---:|
| Same-layer wall-to-wall XY | +2.117 m |
| Other same-layer XY | +1.529 m |
| Layer-change XY | −1.521 m |
| Travel beyond straight XY, including wipes and lifts | +0.582 m |

The independent readers matched all 108,931 moving deposits to 6E,
including wall direction. All 11,426 overhang band and rate assignments
matched the same directed edges. The retraction reader verified 2,149
pairs and 17 skipped gaps. No detached layers were found. Replay reported
zero errors and 440 unknown firmware effects. These are offline checks.

Run the [comparison example](../README.md#comparing-a-reference-slice)
with `SLICER_COMPARE_CACHE=1` and include `182` in the layer arguments.
The warm repeat and a shutdown-only edit each reused all 240 local route
sets and the plate selection. The planned direct XY total agreed with
the listing to within 0.001 mm.

### Directed wall routing

The final milestone 6 run uses the installed X1C profile, 15% Rectilinear
at 0°, aligned seams and a 0.060 mm seam gap. The comparison uses the
same Studio listing throughout. Travel covers the model between deposits,
including wipes and lifts. It excludes startup and shutdown.

| Model measurement | Before milestone 6 | Aligned (6D) | Directed walls (6E) | Studio |
|---|---:|---:|---:|---:|
| Travel | 36.915 m | 34.140 m | 33.593 m | 28.730 m |
| Direct XY gaps | 25.947 m | 26.166 m | 25.718 m | 21.722 m |
| Same-layer wall-to-wall XY | 5.576 m | 6.139 m | 5.759 m | 2.458 m |
| Wall-to-wall gaps over 10 mm | 258 | 278 | 266 | 99 |
| Retraction pairs | 2,254 | 2,326 | 2,298 | 2,199 |
| Filament in moving deposits | 3,750.83 mm | 3,747.99 mm | 3,747.99 mm | 3,861.36 mm |

The [directed search](../crates/slicer/src/planning/islands/walls.rs)
reduced travel by 0.548 m and removed 28 retractions relative to 6D.
Direct XY gaps within layers shortened on 37 layers and were unchanged
on the other 203. Layer 45 had the largest saving at 43.5 mm. The router
scores only direct XY gaps. Later stages choose retractions and lifts.

Against the pre-milestone run (`9055a38`), travel fell by 3.323 m and
retractions rose by 44. Most of the travel saving came from the
[Auto lift changes](#auto-lifts-and-seam-gaps). The remaining 4.863 m
relative to Studio is mostly between walls. Positive distances in the
table represent extra local travel. Values are rounded independently.

| Contribution to the travel difference | Local minus Studio |
|---|---:|
| Direct XY between consecutive walls on one layer | +3.302 m |
| Other direct XY on the same layer | +1.744 m |
| Direct XY between layers | −1.050 m |
| Travel beyond straight XY, including wipes and lifts | +0.866 m |

The independent [listing reader](../scripts/check-x1c-islands.py) with
`--same-deposits` matched all 108,931 moving deposits against the 6D
listing by layer, width, role, XY geometry and multiplicity, preserving
wall direction. All 11,426 overhang band and rate assignments matched
their directed segments. The readers verified all 2,298 retraction pairs
and found no detached layers. Replay reported zero errors and 440 unknown
firmware effects. These checks were offline.

### Aligned wall seams

These runs use the same 0.060 mm seam gap and 15% Rectilinear at 0°.
The local comparison holds **Shorter travel** and the Auto lift policy
fixed. The X1C preset selects Aligned with extra overhang avoidance off.
The reference is the same Studio listing used in the routing comparisons.

| Model measurement | Rear | Aligned (`9053e5c`) | Studio |
|---|---:|---:|---:|
| Travel including wipes and lifts | 34.242 m | 34.140 m | 28.730 m |
| Direct XY gaps | 26.028 m | 26.166 m | 21.722 m |
| Same-layer wall-to-wall XY | 5.589 m | 6.139 m | 2.458 m |
| Wall-to-wall gaps over 10 mm | 261 | 278 | 99 |
| Layer-change XY | 3.027 m | 2.848 m | 3.898 m |
| Same-layer spiral lifts | 167 | 155 | 50 |
| Retraction pairs | 2,258 | 2,326 | 2,199 |
| Filament in moving deposits | 3,747.99 mm | 3,747.99 mm | 3,861.36 mm |

The [alignment stage](../crates/slicer/src/seam/align.rs) joined 729 of
750 external loops into 22 chains. The longest spans 140 layers. It chose
a different candidate on 389 loops before fitting. Across 1,481 inner
and outer loops, 1,480 retained a gap. A warm run and an edit to the
shutdown procedure both reused every seam stage, wall start and local
path order.

Alignment shortened layer-change XY by 0.180 m but added 0.550 m between
walls on the same layer. The small total travel saving includes 12 fewer
spirals. Retractions increased by 68. These measures describe the commanded
motion and cannot establish how visible the seams will be on a print.
The independent readers verified all 2,326 retraction pairs and found
no detached layers. Replay reported zero errors and 440 unknown firmware
effects. The comparison was offline.

### Auto lifts and seam gaps

These offline runs isolate two changes from `9055a38`. All four local
runs use Rear seams and **Shorter travel**. Studio uses Aligned seams.
All runs use 15% Rectilinear at 0°. Travel includes wipes and lifts between
deposits. XY gaps measure the straight distance from the previous extrusion
end to the next start. The spiral column excludes the 239 layer changes
that used spiral lifts in every file.

| Model measurement | XY gaps | Travel | Same-layer spirals | Retraction pairs | Deposited filament |
|---|---:|---:|---:|---:|---:|
| Before | 25.947 m | 36.915 m | 534 | 2,254 | 3,750.83 mm |
| 0.060 mm seam gap only | 26.028 m | 37.030 m | 533 | 2,258 | 3,747.99 mm |
| Auto lift change only | 25.947 m | 34.127 m | 168 | 2,254 | 3,750.83 mm |
| Both changes | 26.028 m | 34.242 m | 167 | 2,258 | 3,747.99 mm |
| Studio | 21.722 m | 28.730 m | 50 | 2,199 | 3,861.36 mm |

With the same 0.060 mm seam gap, the revised overhang masks and pre-wipe
crossing test changed 389 spirals to slopes and 23 slopes to spirals.
That removed 2.788 m of travel.
The XY gaps, retraction count and deposited filament were unchanged.
Of the remaining 4.306 m difference in direct XY gaps, 3.131 m came
from consecutive walls on the same layer. Layer changes were 0.870 m
shorter here than in Studio.

The [comparison example](../crates/profiles/examples/compare_x1c.rs)
accepts `SLICER_COMPARE_REAR_SEAM=1` and `SLICER_COMPARE_CLOSED_WALLS=1`
independently. The independent retraction and island checks on the combined
run verified 2,258 pairs, 11 sparse exceptions and 108,496 deposits and
found no detached layers. Replay reported zero errors and 440 unknown
firmware effects.

### Wall and sparse infill routing

The baseline is `97df4ed` with solid ordering already enabled. Studio used
the same STL and 15% Rectilinear at 0°. Both local runs used **Shorter
travel**. Model measurements exclude startup and shutdown. Estimated times
come from each slicer's own motion model.

| Model measurement | Before | Island routing | Studio |
|---|---:|---:|---:|
| XY gaps between deposits | 34.01 m | 25.95 m | 21.72 m |
| Travel including wipes and lifts | 47.64 m | 36.92 m | 28.73 m |
| Retraction pairs | 2,556 | 2,254 | 2,199 |
| XY gaps over 10 mm | 1,451 | 1,003 | 854 |
| Filament in moving deposits | 3,750.83 mm | 3,750.83 mm | 3,861.36 mm |
| Estimated model time | 30m 27s | 29m 43s | 30m 21s |

The [wall tree](../crates/slicer/src/nesting.rs) and
[island routing](../crates/slicer/src/planning/islands.rs) reduced travel
on layer 110 from 409 to 239 mm. Studio used 225 mm. Across the model,
travel directly between walls fell from 16.71 to 8.10 m and travel between
sparse chains fell from 8.36 to 2.73 m. These reductions include transfers
that now change roles. Total travel fell by 10.72 m after counting every
transfer. The sum of straight XY gaps decreased on 145 layers and increased
on none. Once wipes and lifts were included, layers 36, 178 and 184 gained
6.5, 2.8 and 4.7 mm respectively.

The emitted files matched on all 108,526 deposits by layer, role, bead
width and endpoints, retaining direction on walls. The independent
readers checked all 2,254 retraction pairs, 11 sparse exceptions and 239
layer changes. They found no detached layers. The longest sampled free
fill span was 13.017 mm. This comparison was offline and replay still
reports 440 commands with unknown firmware effects.

### Solid path ordering

This comparison uses **15% Rectilinear at 0°** in Studio and the local
alternating rectilinear pattern. The two local runs use **Shorter travel**
with all three shell options enabled. The baseline is `79c0189`. Times
are model estimates from different estimators. Travel includes wipes and
lifts between deposits. Startup and shutdown are excluded.

| Model measurement | Before | Open solids ordered | Studio |
|---|---:|---:|---:|
| Travel | 62.49 m | 47.64 m | 28.73 m |
| Retraction pairs | 3,661 | 2,556 | 2,199 |
| Layer 38 travel | 5,392 mm | 284 mm | 264 mm |
| Layer 43 travel | 4,508 mm | 528 mm | 340 mm |
| Filament in moving deposits | 3,750.83 mm | 3,750.83 mm | 3,861.36 mm |
| Estimated model time | 33m 53s | 30m 27s | 30m 21s |

On layers 38 and 43, alternate clips from the same thin strip lay on
opposite sides of the hull. The [local planner](../crates/slicer/src/planning.rs)
now orders eligible strokes within each pass. On those two layers the
number of XY gaps over 10 mm between consecutive shell deposits fell
from 311 to 7. Studio had 5. The remaining whole-model travel difference
includes wall and sparse infill transfers.

Comparing the local listings by layer, role, bead width and undirected
endpoints preserved all 108,526 deposits including multiplicities. The
independent readers found no detached layers and verified all 2,556
retractions. The longest sampled unsupported fill span remained 13.017 mm.
These checks were offline.

### Connected sparse rectilinear infill

The [Rust sweep](../crates/slicer/src/connect/sweep.rs) ports Bambu Studio
[02.09.02.62, FillRectilinear.cpp](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L2825-L2949).
The previous local implementation paired adjacent strokes with a 5 mm
limit. The two local controls below predate vertical shell reinforcement
and share the object-centred grid.
The Studio Benchy reference uses **grid** infill and a different time
estimator. Its column gives context for the overall gap.

| Model measurement | Previous local | Current, turns off | Current, Auto | Studio |
|---|---:|---:|---:|---:|
| Layers | 240 | 240 | 240 | 240 |
| Travel including wipes and lifts | 61.52 m | 61.78 m | 51.19 m | 30.13 m |
| Retraction pairs between deposits | 4,256 | 4,338 | 2,969 | 2,124 |
| Filament in moving deposits | 3,656.97 mm | 3,596.65 mm | 3,761.05 mm | 3,848.94 mm |
| Moving deposits | 81,734 | 77,995 | 105,335 | 51,547 |
| Depositing path | 112.79 m | 110.97 m | 115.93 m | 118.32 m |
| Estimated model time | 36m 07s | 36m 12s | 32m 56s | 31m 13s |

Auto produced 660 chains with 1,508 turns from 2,730 raw clips. Off uses
all the raw clips. The sweep can discard shallow boundary crossings or
merge fragments on the same scanline, so subtracting chains from clips
would overcount the turns. Relative to the previous implementation, Auto
saved 10.34 m of travel and 1,287 retractions while using 104.08 mm more
filament. Following contour vertices raised the count of extruding moves
shorter than 0.1 mm from 7,792 to 21,431.

Use `SLICER_COMPARE_SEPARATE_INFILL=1` with `compare_x1c` to reproduce
the current control. Turning off connections retains the new grid.
On the Auto file, replay reported no errors. Independent checks found
no detached layers or retraction mismatches. **The port has only been
checked offline.** The checks cannot establish physical adhesion, finish
or the effects of opaque firmware commands.

#### Rectilinear reference cases

The [block tests](../crates/slicer/tests/connected.rs) compare object-local
paths from the Studio CLI using 0° Rectilinear, 15% overlap and 0.45 mm
sparse width. They allow whole chains to be reordered or reversed. On
layer 10 at 15%, the 20 × 20 × 5 mm block produced a single seven-stroke
chain. A centred 6 × 6 mm through-hole produced two chains of two and eight
strokes. The longer chain follows 10.372 mm of the hole contour. Free ends
are 0.020 mm inside the sparse mask and turns are another 0.183 mm inward.

With two inner-first classic walls and five top and three bottom layers,
the holed block matched Studio's sparse vertices on layers 4–19 at 15%,
30% and 85% density. Layer 20 now reserves bridge rims around the
outside and the hole. Both shell paths have 0.383 mm beads and a 0.060 mm
seam gap. Their straight centrelines are 0.965 mm from the outside wall
and the hole. The sparse chains match Studio's topology at all three
densities, with at most 0.001 mm deviation in each coordinate on layer 20.

A second fixture shears six 10 × 15 × 4 mm blocks in X by 1.2, 2.6,
3.8, 5.2, 7.2 and 9.6 mm at their tops. On layer 15 the floating detector
slows four open returns to bridge speed. Disabling detection keeps their
entry and exit coordinates, and all four run at vertical shell speed.
Closed loops on the holed block keep vertical shell speed in both cases.

The Rust port fits a width per path using integer offsets. Studio's
[concentric generator](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillFloatingConcentric.cpp#L879-L939)
uses Arachne to vary the width along a path. Tapers, branch transitions,
seams and the resulting travel and material use can differ.

On 3DBenchy some of the long offsets ran parallel to the preceding
sparse lines, leaving up to 20.152 mm of uninterrupted unsupported fill
on layer 73. The local generator now checks edges across the lower
sparse region, excluding a one-pitch landing margin. If an edge spans
more than the 6 mm narrow-fill diameter and the island admits several
beads, it uses transverse solid strokes when every stroke is shorter
than the offending span. This local fallback leaves single-bead rims
intact. The independent 14 mm export limit still applies.

With the X1C Standard profile, the fallback applied to one island on
each of layers 71–90 and 187. The longest unsupported fill run was
13.006 mm on layer 184. Sampling the emitted moves at 0.04 mm intervals
gave 13.017 mm. All 624 internal bridge strands had contact at both
ends. The independent reader agreed with the 108,526 planned deposits
across 240 layers, and the desktop export matched the CLI file byte
for byte. The archive comparison checked the shell settings against
the Studio project. The local Benchy uses rectilinear infill and the
reference Benchy uses grid. This was an offline check. Replay still
reports 440 commands with unknown firmware effects.

The measurements below describe earlier revisions unless explicitly
marked otherwise.

### X1C progress reporting

The 20 × 20 × 5 mm block printed from `421d178` reached layer 25 of 25.
The operator reported a good finished part. Progress stayed at 0% and the
job was reported as failed after parking. The file contained layer
notifications but lacked percentage and remaining-time commands. The
cause of the final job status remains unconfirmed.

The subsequent offline export adds 102 display updates for the block
and 137 for 3DBenchy. The initial commands are `M73 P0 R3` and
`M73 P0 R37` respectively. These estimates cover model time and exclude
printer procedures. Both listings end with `M73 P100 R0` after shutdown.
Removing only the new display commands reproduced both previous standalone
files byte for byte. The independent plate check also verified every layer
notification and the progress sequence. The X1C subsequently reported
100% and FINISH at layer 240 of 240 for the separate-stroke Benchy from
`ae7529b`, with no alerts in the final telemetry.

### Studio viewer timing control for the earlier file

Opening the local file directly in Studio gave an implausible **5h 17m**
model estimate and 22m 24s preparation. Opening Studio's own raw reference
gave 31m 13s and 7m 15s. Replacing just line two of a *copy* of that reference
with a neutral diagnostic comment changed these to **5h 41m** and 22m 24s.
All executable bytes and even Studio's original time comments were identical.
Studio's [producer-dependent configuration loading](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode/GCodeProcessor.cpp#L2470-L2524)
is consistent with this result. The export identifies its producer as
`experimental_slicer`. Treat Studio's estimates for unfamiliar generators
as unreliable. The reader test checks paths separately from estimates.

### Milestone 5 travel and wiping

The X1C file uses a 2 mm reverse wipe, 0% stationary pre-retract and a
0.4 mm Auto lift for retracted transfers through Z 249 mm. A full wipe
withdraws 0.76 mm while moving and finishes with 0.04 mm at rest.
A shorter stroke moves less filament and finishes the balance at rest.
Each recovery returns exactly 0.8 mm. Neither the wipe nor the lift
contributes to deposition.

All **78,187** deposited XYZ endpoints and E words matched the 4E file
in order. All **4,508** retractions included a wipe. Auto chose **3,462**
slopes and **1,046** spirals, including all **239** layer changes.
Travel increased by 16.71 m and the estimate by 5m 10s relative to 4E.
Studio uses helical `G3` moves in the reference. This planner approximates
one turn with 32 linear segments, so preview, velocity limits, validation
and replay all consume the same geometry. The overhang test uses adjacent
object outlines. It does not predict actual curling or guarantee clearance
from a warped part.

The [independent reader](../scripts/check-x1c-retractions.py) checked
the block, tower, pocket, span, ramp, slopes and Benchy against their own
comparison JSON. It reconstructed reverse strokes, negative E, stationary
finishes, lift shape, clearance, velocity limits, recovery and sparse
exceptions. The [contact reader](../scripts/check-x1c-islands.py) also
passed all seven files. Ten altered control listings were rejected,
including a changed intermediate slope height, a missing wipe, excess
wipe speed, a distorted spiral and incorrect recovery.

The GCode Preview parser and interpreter independently recovered the
deposition coordinates, layer count, filament and retraction totals on
all seven files. The Benchy archive check matched the Standard tool's
wipe, lift and retraction fields in the Studio reference and matched
the embedded executable to the standalone export. Built-in replay
checked 142,360 spatial moves with zero errors and zero machine
warnings. **440 vendor commands still have opaque firmware effects.**
These results cover offline validation only.

### Retraction and travel before profile lifts

The imported X1C policy retracts 0.8 mm at 30 mm/s on transfers of at
least 1 mm and on every layer change. Honoring the latter added 23 short
transitions to the previous run. For this filament the process also selects
automatic infill retraction reduction. See Studio's
[settings](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/PrintConfig.cpp#L5003-L5020)
and [automatic policy](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L7753-L7774).

At that milestone **Infill links** considered only consecutive sparse strokes on
one layer of one object. Of 2,720 Benchy candidates, 480 exceeded 10 mm
and 1,563 failed the closed sparse area test, which also rejects ambiguous
vertex contacts. All 677 remaining links cleared the walls. The longest
was 8.430 mm. These decisions are cached in local coordinates and matched
to actual directed moves after placement. Disable the policy with
`SLICER_COMPARE_NO_REDUCTION=1` for the comparison run.

| 4E direct travel, all 239 layer changes retracted | Reduction off | Reduction on |
|---|---:|---:|
| Retraction pairs | 5,185 | 4,508 |
| Estimated model time | 32m 12s | 31m 32s |

The earlier direct-travel check read the
E-only moves around each transfer and checked exceptions against the plan's
sparse polygons and the walls reconstructed from G-code. It rejected all
seven mutations covering missing or extra moves, prime magnitude or speed,
missing or misassigned exceptions and a hole added across an allowed link.

### Unsupported runs

The bridge direction search now counts actual bead ends when comparing
landings. On the two-pillar slab, the longest unsupported fill run fell
from 13.51 mm along the opening to 9.58 mm across it. **Check islands**
measures gaps between contact intervals along whole wall paths, including
across the seam, and separately along each fill line. The independent
[contact reader](../scripts/check-x1c-islands.py) samples the emitted paths
at intervals up to 0.04 mm. All seven files matched the analytical results
within 0.042 mm per layer.

| Sampled longest run | Local | Studio |
|---|---:|---:|
| Slab across 10 mm opening | 9.590 mm | 9.595 mm |
| Benchy cabin wall, layer 177 | 18.888 mm | 18.804 mm |
| Benchy roof fill, layer 184 | 13.017 mm | 12.991 mm |

Export rejects uninterrupted gaps above 19 mm on walls or 14 mm on fill.
These rounded bounds describe the tested examples. They are **not material
ratings**. The checks also require appropriate speeds, bridge landings,
contact between layers and no detached islands. A longer test bridge,
floating pieces, a large cantilever, missed islands and an unsliced shell
were rejected before file creation. The checks do not predict warping,
stringing or whether small features survive printing.

### Evidence for this revision

The block, tower, pocket, ramp, slopes, slab and Benchy passed independent
GCode Preview reads of their standalone files, retraction and contact
checks and [17-part archive comparisons](#sliced-plate-inspection).
The desktop profile-selection and save test reproduced the CLI Benchy
byte for byte and rejected a moved model against the old preview. The
interactive test window remained on the loading frame, so the native
file chooser itself remains unverified.
For Benchy, replay checked 95,943 XYZ moves and 104,959 model commands
with zero errors. Peak encoded flow was 21 mm³/s and cumulative extrusion
rounding error stayed within 0.5 nm. All 630 bridge lines landed at both
ends. All 1,059 scheduled executable procedure commands matched Studio.
The 440 commands with opaque effects occur inside reviewed procedures.
The export gate checks the sequence and dynamic parameters but cannot
simulate proprietary firmware. See the [reproduction commands](../README.md#independent-reader-check).

| Artifact | SHA-256 |
|---|---|
| Upright 3DBenchy STL | `6ab57f1c3f8e86bc3cbd302c6fa6270acf06277c6335454e922419c25d42e97e` |
| Studio plate G-code | `3669c4d494838943924b2767901347bbb6a69aa29a363a63dbef14d8ea43696c` |
| Local standalone G-code, 4,564,643 bytes | `ae2bda6c8e6981450c5c74d65266f91e626ee732bfb02a30a6175a5107edfb5c` |
| Local inspection listing | `362abf63ad3d846cede028b1f38a2cce84f07e6eaacbdda2adf65bb5fe9c27a7` |
| Local inspection archive | `ace75d326cc437f77a99e1e1b1e8259be92a1d36684f03c03c69902eb66f6f7d` |

The following sections record earlier experiments. Their numbers and
output restrictions describe those revisions.

## Vertical shell reinforcement

The earlier wall-speed checks exposed four layers with substantial open
space under the wall paths. To identify the cause, we sampled those paths
at 0.05 mm intervals and looked up the closest strand in the previous
Studio layer at each unsupported XY point. Studio's top surface covered
nearly all of these points on layers 33, 43 and 103. The long pair of
lines on layer 75 lay over Studio's floating vertical shell on layer 74.
Reducing speed alone could never supply that material.

The Studio project and resolved G-code both specify
`ensure_vertical_shell_thickness = enabled`. The installed process JSON
inherits the application default implicitly. In our implementation
**Vertical shell** compares the current unexpanded fill boundary with
those of the other layers in the skin depth. With this profile that means
four layers above and two below. **Reinforce fill** converts the affected
part of sparse fill to solid before bridge detection. This follows the
idea of [intersecting neighboring fill boundaries](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/PrintObject.cpp#L2384-L2474)
and [filtering narrow features](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/PrintObject.cpp#L2477-L2529).
The current archive includes the actual narrow and floating detection
flags, minimum thickness values and tool-specific vertical shell speed.
The controlled comparison below predates the separate shell path roles.

### Controlled comparison

Both local columns below use the same refined routing. Set
`SLICER_COMPARE_NO_VERTICAL_SHELL=1` for the first column and leave it unset
for the second. The independent layer reader measured sampled open wall
length on the actual listings using the same tolerance as the
[wall support check](#partial-wall-support). Layer numbers are one-based.

| Model or layer | Off | On | Studio |
|---|---:|---:|---:|
| Tower, layer 16 | 37.25 mm | 0 mm | 0 mm |
| Pocket, layer 16 | 14.51 mm | 0 mm | 0 mm |
| Benchy, layer 34 | 30.25 mm | 0 mm | 0 mm |
| Benchy, layer 44 | 37.16 mm | 0 mm | 0 mm |
| Benchy, layer 75 | 30.31 mm | 1.82 mm | 1.72 mm |
| Benchy, layer 104 | 13.43 mm | 0 mm | 0 mm |
| Benchy, all layers | 271.66 mm | 156.67 mm | 147.83 mm |
| Benchy, open length above 10 mm/s | 69.99 mm | 44.61 mm | 50.84 mm |

Each control starts with a 34 × 26 × 3 mm base. Above Z3 the tower adds
a centered 14 × 10 × 3 mm block. The pocket adds a 3 mm rim around a
centered opening of the same dimensions. Only the four layers immediately
below the step changed classification. The mask area summed across those
layers was 156.73 mm² on the tower and 181.43 mm² on the pocket. The
plain block required no extra material and its embedded G-code stayed
byte-identical. Benchy gained solid fill on 172 layers, totaling 3,397.50 mm²
across layers. The largest per-layer difference between solid area gained
and sparse area removed was 0.0041 mm² or less after integer clipping.

| Benchy measurement | Off | On | Studio |
|---|---:|---:|---:|
| Model filament | 3,391.27 mm | 3,621.92 mm | 3,848.94 mm |
| Travel | 38.87 m | 46.53 m | 30.13 m |
| Retractions between deposits | 4,666 | 5,162 | 2,124 |
| Moving deposits | 70,434 | 78,187 | 51,547 |
| Model estimate | 28m 35s | 32m 11s | 31m 13s |

The added solid lines make travel and retractions worse. With the previous
routing, reinforcement required 47.52 m and 5,192 retractions. A first
experiment shortened travel to 44.30 m but raised retractions to 5,279.
The retained refinement compares the two connections changed by a path
reversal and requires that neither sorted length increase. It saved
0.99 m and 30 retractions on the reinforced slice. Travel within sparse
infill accounted for about 15.86 m and 2,673 retractions. That local
slice used separate rectilinear strokes. Studio used grid and enabled
automatic infill retraction reduction.

### Offline validation

The block, tower, pocket, span, ramp, slopes and Benchy passed independent
GCode Preview reads and 17-part plate comparisons. The checker verifies
the shell setting and the Standard tool's bridge and overhang speeds in
the project metadata. Benchy's embedded G-code SHA-256 was
`44ede4df5402c258bf071afa70889d9705aab3b2bdb7fbca4d26b05aa5edd0a5`.
Replay checked 95,943 XYZ moves and 106,267 model commands. The encoded
peak was 21 mm³/s. All 1,059 scheduled procedure commands matched Studio.
Both models in the eight-run bridge matrix passed motion replay in every
variant. Forcing X on Benchy left 52 starts and 47 ends unsupported
across 595 bridge lines. The writer rejected this run with 99 geometry
violations and published no file. All 630 automatic bridge lines had
contact at both endpoints.

At this point the writer only supported local inspection. There were 440
opaque firmware effects in replay. Printer acceptance, material adhesion,
sag and actual print quality remain unverified. No hardware was operated.

## Partial wall support

Four straight paths on the test slab crossed a 10 mm opening at
200–263 mm/s. Each had contact on both pillars, so checking the whole
move missed the gap. Studio split all four crossings and commanded
50 mm/s in the middle. Both the local and Studio tests used two
12 × 15 × 3 mm pillars and a 34 × 15 × 2 mm slab starting at Z3.

The new **Wall bands** stage finds the open intervals analytically
against the previous layer's round-ended beads. It estimates partial
support using the signed distance from the centerline to the previous
material boundary. This keeps a retreating outside wall fast even when
a space between sparse lines leaves it with little direct bead contact.
The calculation approximates [Studio's lower-slice offsets](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/PerimeterGenerator.cpp#L1732-L1752).
The local fraction is the signed distance plus half a bead width, divided
by half the sum of bead and nozzle widths. Positive distances are outside.
Fractions up to 1/8 use ordinary speed. Above that, the degree is
`min(4, 1 + 4 × (fraction − 1/8) / (7/8))`. The stage stores the highest
sampled degree in each contiguous band, in thousandths. New pieces have a
nominal minimum length of 0.10 mm before grid rounding. A narrower gap
borrows length from the adjacent supported portions.

**Speed** applies [rate interpolation](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L6538-L6565)
using the selected process or [filament override](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L5989-L6046).
The reference uses the process values of 0, 50, 30 and 10 mm/s.
For a [straight crossing](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/PerimeterGenerator.cpp#L214-L248),
our rule requires a gap and two continuous supported shoulders each at
least two bead widths long, with material under both shoulders one width
from the gap. **Overhangs** checks that the actual execution order keeps
the shoulders contiguous. All four test crossings now run at 50 mm/s.
Our inner and outer free lengths are 9.55 and 9.58 mm. Studio used 9.60 mm.
Our policy retains the original wall widths, extrusion and acceleration
rules. Studio used 0.45 mm width for all four crossings.

A second control uses six 10 × 15 × 4 mm rectangular prisms spaced 25 mm
apart along X. Each top is translated by 20 times the indicated step in X.
The measured speeds below are for the advancing outer wall on layer 11.
The opposite walls stayed at 200 mm/s in both new and Studio listings.

| Step per 0.20 mm layer | Previous mm/s | Current mm/s | Studio mm/s |
|---|---:|---:|---:|
| 0.06 mm | 200 | 185 | 200 |
| 0.13 mm | 200 | 68 | 65 |
| 0.19 mm | 200 | 39 | 38 |
| 0.26 mm | 200 | 23 | 24 |
| 0.36 mm | 200 | 10 | 10 |
| 0.48 mm | 10 | 10 | 10 |

The [independent reader](../scripts/check-x1c-islands.py) checks whole
moves for positive contact. It also samples within each wall at intervals
of at most 0.08 mm, allowing 1.5 µm for rounding the two centerlines.
The two tests answer different questions. Splitting a move can increase
the count of entirely unsupported moves even with unchanged geometry.

| Benchy measurement | Whole-move policy | Current | Studio |
|---|---:|---:|---:|
| Length of moves with no contact | 112.44 mm | 222.37 mm | 51.31 mm |
| Sampled length over open space | 271.61 mm | 271.66 mm | 147.83 mm |
| Sampled open length above 10 mm/s | 173.38 mm | 69.99 mm | 50.84 mm |
| Model deposits | 67,212 | 70,434 | 51,547 |
| Retractions between deposits | 5,162 | 4,686 | 2,124 |

All 69.99 mm in the faster local group were 24 straight spans at 50 mm/s.
The reader verified their landings against the actual ordered wall strokes
and the layer below. The remaining 201.66 mm ran at up to 10 mm/s.
It rejected the previous Benchy on layer 14, the unsplit slab on layer
16 and a slab span changed from F3000 to F3001. Sampling can miss a tiny
gap. The difference in total open length remains a geometry issue.

Four layers account for 109.43 mm of the 123.82 mm net excess. Layer
numbers here are one-based. The Studio roles are clues for comparing
the layers immediately below these walls. The measurements alone cannot
establish which change would close the gap.

| Layer | Local open length | Studio open length | Nearby difference |
|---|---:|---:|---|
| 34 | 30.25 mm | 0 mm | Studio used more inner wall on layer 33 and marked floating vertical shell on 34. |
| 44 | 37.16 mm | 0 mm | Studio used more wall and solid coverage on 43 and marked floating vertical shell on 44. |
| 75 | 30.31 mm | 1.72 mm | Studio used floating vertical shell on 74 and 75. Two local wall lines account for about 28.5 mm. |
| 104 | 13.43 mm | 0 mm | Studio used gap fill on 103 and 104. |

Reproduce the breakdown with `--layers` on both listings and compare
`sampled_free_mm` by layer. The earlier whole-move policy can be selected
with `SLICER_COMPARE_WHOLE_WALLS=1` in the comparison example.

The slicer added 3,222 vertices with at most 0.708 µm displacement from
their chords. It classified 11,087 partial moves and 365 unsupported moves
in addition to the spans. The local model estimate rose from 1,627.83 s
to 1,718.64 s. The filament difference was under 0.00005 mm. All eight
block and Benchy bridge and cutting-plane controls passed replay.
The block archive was byte-identical. Benchy passed 80,381 XYZ checks,
89,753 replayed model commands and the 21 mm³/s flow ceiling.
All 1,059 scheduled procedure commands matched Studio.

All five local listings passed GCode Preview and the 17-part archive
comparison. Benchy's embedded G-code SHA-256 was
`381794283e7355d7adab1c60af6d25ef08b12c67f204d1a4cb56172691dcf02c`.
There are still 440 opaque firmware effects in replay. The archives
remain inspection-only. These checks cannot establish firmware behavior,
adhesion or sag. No file was sent to a printer.

## Earlier whole-move policy

The Studio reference commands 10 mm/s across 51.309 mm of Benchy wall
moves with no direct bead contact below. The local equivalent reached
263.199 mm/s. On the ramp control Studio commanded 10 mm/s for 144.21 mm
and 50 mm/s for 0.19 mm. We measured the actual modal feed on moving
extrusions in both files, excluding travel and E-only moves.

The X1C process has overhang slowdown enabled. The standard tool slot
sets `overhang_totally_speed` to 10 mm/s. The layer check records wall
segments without positive-area contact anywhere along the move. A second
stage matches those directed segments after placement and sequencing.
**Speed** limits them before flow and acceleration planning. The 20 mm/s
cooling floor cannot raise a lower limit. **Check flow** verifies modal
feed at the corresponding move indices during replay. The viewer reports
these moves as `Overhang wall`.

| Model | Local affected moves | Length | Peak before | Peak after |
|---|---:|---:|---:|---:|
| Benchy | 168 across 28 layers | 112.436 mm | 263.199 mm/s | 10 mm/s |
| Ramp | 19 | 144.020 mm | 200 mm/s | 10 mm/s |
| Block | 0 | 0 mm | — | — |

The independent reader recomputed contact on the exported listings,
matched the counts on every layer and rejected the earlier ramp file
against the new limit on layer 2. GCode Preview verified all three files.
The block archive was unchanged. For Benchy, removing feature comments
and feed words gave identical executable motion before and after the edit.
Model time rose from 1,617.89 s to 1,627.83 s with the same 3,391.267 mm
of filament. The 1,059 scheduled procedure commands still match Studio.

## Shells and layer support

The original preview accepted a floating second solid in the same STL as
a grounded block. Its walls touched its own fill, so the bridge endpoint
check passed. A second problem was total loss of thin solids, even when that
left the top 2 mm of the model empty. A count of nonempty layers could
miss both failures.

**Shells** uses the actual welded, oriented triangles and records which
edge-connected components intersect a plane in a nonzero segment. It
counts unbalanced directed edge uses, including open horizontal caps.
This permits shared edges with balanced incidence. It does not certify
a manifold or detect all self-intersections.

**Check islands** assigns path midpoints to the innermost containing
contour. It uses unsimplified material regions before elephant foot
compensation and the final wall, fill, skin and bridge paths. Nominal
round-ended strokes form a connected group when they overlap in positive
area. Each group above the bed must touch material on the immediately
preceding layer. A gap in the layer schedule provides no support.
For each group we measure the furthest extension of its centerlines
beyond the convex hull of all previous strands it contacts. A bridge
between two pillars can pass this test. A long extension beyond one
pillar fails. The local 3 mm limit is a conservative screening choice.
Studio uses its own [overhang geometry](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/Support/SupportMaterial.cpp#L1474-L1498)
and a [6 mm cantilever warning threshold](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/PrintObject.cpp#L6321-L6333).

The check is keyed on the local region and a three-layer window of paths.
The next layer is used only to classify detail loss. Changing XY placement,
speed or the cantilever threshold reuses those measurements. The threshold
feeds **Validation**. Changing an object's walls rechecks that object's
affected layers. A warning links to its first affected layer even if no
move survives at that location.

The [independent reader](../scripts/check-x1c-islands.py) reconstructs
strokes from XY, positive relative E, line widths and arcs tessellated
to 0.001 mm nominal chord error. Its spatial index and GEOS distances
agreed with the Rust plan on each local layer to 1 µm. Both local archives
were byte-identical to their pre-check versions.

| Listing | Moving deposits | Layer groups | Detached groups | Maximum reach |
|---|---:|---:|---:|---:|
| Local Benchy | 78,187 | 612 | 0 | 0.868 mm |
| Studio Benchy | 51,547 | 578 | 0 | 0.868 mm |
| Local block | 711 | 25 | 0 | 0.269 mm |
| Studio block | 1,518 | 25 | 0 | 0.269 mm |

| Control geometry in one STL | Observed outcome |
|---|---|
| 12 × 12 × 5 mm block plus a separate 7 × 7 mm solid from Z2 to Z4 | Both listings had a detached group on layer 11. Studio warned and the new local writer rejected it. |
| Same test with a 0.61 mm wide floating strip | Local export blocked on layer 11. Grounding the strip passed. |
| 8 × 8 × 2 mm base under a 20 × 8 × 1 mm slab, flush at one end | Both listings reached 12 mm on layer 11. Studio warned and the local writer rejected it. |
| Two 8 mm pillars supporting a slab over a 5 mm gap | Both listings had contact on both sides. Local export passed. |
| Grounded 0.31 mm strip beside the block | Both slices lost the strip. The local writer rejected the missing region. |
| Separate 0.06 mm high solid | Neither slice sampled the solid. The local writer rejected the unsliced shell. |
| Narrow 0.28 mm spire extending 2 mm above the block | The local writer rejected all 35 missing sections. |

Benchy itself had nine regions without a centerline on layers 31, 32, 36,
65, 90, 105 and 137. Studio also had no centerline in those regions.
The largest measured 0.514 mm². Every vertex of each region lay within
0.035 mm of a nominal bead on one adjacent layer in the local listing.
These omissions remain visible as **Omitted details**. The X1C policy
permits this only for a single shell, at most 1 mm² per region, with
material present on all three layers and every contour vertex within
0.050 mm of a bead footprint on the same adjacent layer. First and last
layers have no allowance. A test covers a small separate solid resting on
a larger one that would otherwise qualify.

These are geometric screens. A convex hull can span a deep concavity,
and a connected group may include individual lines with no contact below.
For instance a ramp advancing 0.6 mm per layer passed despite 144 mm of
outer wall moves without direct contact below. A favorable result gives
no guarantee of print order, adhesion, bridge sag or thermal behavior.

## Carriage coordinates and cooling

The original model listing was 2 mm high in Y. Changing only
`extruder_offset` from `0x2` to `0x0` in a copy of Studio's X1C profile
isolated the cause on the block. After excluding progress estimates,
the only changed executable words were 1,766 Y coordinates, by 2 mm
within 0.001 mm rounding. The probe command and plate footprint stayed
fixed. The X1C emitter now subtracts the tool offset for the approach and
model motion. Replay independently checks those coordinates against the
plate plan. Changing this setting reuses the geometry, job and print facts.

| Model deposit bounds in mm | Local | Studio |
|---|---|---|
| Benchy X | 98.209–157.790 | 98.209–157.783 |
| Benchy Y | 110.708–141.292 | 110.708–141.292 |
| Block X | 118.210–137.790 | 118.210–137.790 |
| Block Y | 116.210–135.790 | 116.210–135.790 |

Relative to the previous local listings, 77,160 Benchy lines and 1,296
block lines changed only in Y. Extrusion and path lengths stayed fixed.
The next comparison isolated two missing auxiliary fan requests per model.
Both local listings now add `M106 P2 S0` on startup and `M106 P2 S178` for
the second layer. The Python archive check and Rust comparison observe
the same part and auxiliary PWM values as Studio at every moving deposit.
Both are zero on layer one, then 255 and 178 respectively. The chamber
fan remains under the vendor procedures. Airflow and cooling performance
remain unmeasured.

The generic cooling policy added 34 stationary waits totaling 24.623 s
to the final deposits of Benchy layers 202–235. Neither Studio reference
had a model dwell. Studio's [slowdown solver](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode/CoolingBuffer.cpp#L292-L328)
uses the minimum adjustable feed when the target is unreachable. The X1C
policy now continues at this floor without imposing a stop. The only
listing changes were removal of those 34 waits. The block was unchanged.
The estimated Benchy model time fell from 1,642.71 to 1,617.89 s including
the change to braking. The four-second target is still unmet on 34 layers.
The largest predicted shortfall was 1.038 s on layer 203. The solver
reports these deficits so they remain visible during inspection.

## Sliced plate inspection

Studio's [sliced export](https://github.com/bambulab/BambuStudio/blob/master/src/slic3r/GUI/Plater.cpp#L25793-L25855)
includes G-code and skips the editable mesh. Its
[minimum-save CLI mode](https://github.com/bambulab/BambuStudio/blob/master/src/BambuStudio.cpp#L8870-L8874)
provides a repeatable reference. Use the same resolved machine, print and
filament JSON presets as the original comparison. Use a fresh output directory.

```sh
mkdir -p target/studio-plate
/Applications/BambuStudio.app/Contents/MacOS/BambuStudio \
  --load-settings "$PWD/machine.json;$PWD/process.json" \
  --load-filaments "$PWD/filament.json" --arrange 1 --orient 0 --slice 0 \
  --min-save --outputdir "$PWD/target/studio-plate" \
  --export-3mf studio-boat.gcode.3mf "$PWD/3DBenchy.stl"
```

The G-code embedded in Studio's minimum-save Benchy matched the original
Studio reference byte for byte. Both local archives contained the same 17
part names as Studio's exports. Their embedded G-code matched the separate
local listings checked in the reader. The [archive checker](../scripts/check-x1c-plate.py)
read both ZIPs independently of the Rust writer. It matched every scheduled
executable procedure command including the dynamic probe and parking moves.

| Measurement | 3DBenchy | 20 × 20 × 5 mm block |
|---|---:|---:|
| Local archive size | 1,011,010 bytes | 24,385 bytes |
| Layer range in the plate | 0–239 | 0–24 |
| Largest contact boundary difference | 0.00176 mm | 0.00001 mm |
| Local contact area | 454.404782 mm² | 400 mm² |
| Studio contact area | 454.402252 mm² | 400 mm² |
| Unknown firmware effects in replay | 440 | 225 |

The contact area comes from the first material section before elephant
foot correction. The local Benchy picking image and Studio's each cover
5,906 pixels. Object identifiers are local to each package. Our project
metadata records the actual rectilinear infill, while Studio used grid.
Our time and material estimates cover model motion and exclude vendor
startup and purge operations.

The archive gate requires the reviewed X1C procedure sequence for this
profile. It compares normalized startup and shutdown command fingerprints,
checks the filament commands directly and verifies the variable probe
rectangle, three Z moves and per-layer notifications against the plan.
A new vendor sequence requires separate review. Matching an executable
sequence cannot establish how undocumented firmware will execute it.

Studio's CLI reported one plate and the expected thumbnail references
for both producers, then returned −6 on the empty editable model for both.
It skipped the local project settings. The
[producer check in Studio's reader](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/Format/bbs_3mf.cpp#L4269-L4275)
is a likely reason. The local package identifies its producer as
`experimental_slicer`. In a subsequent desktop test, Studio opened its own
minimum-save archive. For our mesh-free `.preview.gcode.3mf`, Open Project
reported that the file contained no geometry. This archive remains for
offline inspection only. The standalone `.gcode` opened successfully via
the [macOS file handler](https://github.com/bambulab/BambuStudio/blob/master/src/slic3r/GUI/GUI_App.cpp#L8010-L8069).

## Independent reader check

We ran [GCode Preview](https://github.com/xyz-tools/gcode-preview) 3.0.0-alpha.7
with Three.js 0.185.0 in offline Chromium. The reader processed the local
and Studio files in full. A second read isolated the local model, keeping
the approach for the initial position and extrusion modes. The reader
recovered the following results from the local files.

| Reader measurement | 3DBenchy | 20 × 20 × 5 mm block |
|---|---:|---:|
| Model layers | 240 | 25 |
| Full file planes, local / Studio | 241 / 241 | 26 / 26 |
| Depositing moves | 78,187 | 711 |
| Depositing path | 111,737.200 mm | 12,956.706 mm |
| Model filament | 3,621.923 mm | 429.161 mm |
| Retractions between deposits | 5,162 | 150 |
| Highest model plane | 48 mm | 5 mm |

Every model deposition segment had the same start and end coordinates in
the isolated read and the corresponding suffix of the full-file read.
Model metrics and bounds matched our source-map report. The initial transfer
adds one retract and recovery. Both full-file reads also include startup
extrusion at Z 0.3 mm, between the first two regular model planes.
This generic reader follows the commands in file order. It cannot determine
which firmware branches will execute on an X1C.

Changing the block's extrusion words while keeping its report unchanged
failed the reader's filament check. The local writer refused an existing
filename, a directory traversal and an earlier forced-X Benchy with 99 unsupported
spans. The [repeatable check](../README.md#independent-reader-check) also
produces an interactive view of the deposited model paths.

Studio supplied the reference files via its CLI. The later
[desktop check](#local-g-code-export) used the standalone export.
The inspection copies are for diagnosis only.

## X1C motion limits and feature acceleration

The X1 Carbon 0.4 mm machine profile now supplies all four setup commands.
They match both Studio reference files exactly.

```gcode
M201 X20000 Y20000 Z500 E5000
M203 X500 Y500 Z20 E30
M204 P20000 R5000 T20000
M205 X9.00 Y9.00 Z3.00 E2.50
```

Studio's [legacy Marlin setup](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L3847-L3874)
sets the travel maximum equal to the print maximum, even though the preset
lists 9,000 mm/s² for travel. The [writer](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCodeWriter.cpp#L249-L305)
then uses shared `M204 S` requests. The following values come from the
resolved process and the measured moves in both files. They follow
Studio's [feature selection](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L6964-L6991)
and [short approach rule](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L7571-L7587).

| Model phase or destination | Requested acceleration (mm/s²) |
|---|---:|
| First-layer deposition | 500 |
| Approach and first-layer travel | 6,000 |
| Outer wall after the first layer | 5,000 |
| Travel under 2 mm in XY into that wall | 250 |
| Exposed top surface | 2,000 |
| Inner walls, buried solids, sparse infill, bridges and ordinary travel | 10,000 |

We classified 652 top strokes on Benchy as exposed and 3,044 as buried
after the first layer. On the block the split was 49 and 147. Holding the
surface rate over short level transfers between exposed strokes removed
1,118 switches on Benchy and 96 on the block. The block now enters the
surface rate once, as in Studio. Splitting connected strokes into separate
paths still causes more first-layer rate changes on the block.

| Offline measurement | 3DBenchy | 20 × 20 × 5 mm block |
|---|---:|---:|
| Local XYZ moves checked | 77,159 | 1,295 |
| Local model acceleration changes | 2,127 | 157 |
| Studio acceleration changes in the layer window | 2,757 | 80 |
| Local estimate with axis limits alone | 22m 33s | 2m 08s |
| Local estimate with feature limits | 27m 23s | 2m 29s |

The local counts exclude the explicit approach reset. Studio's window
includes transfers at the model boundary. The estimators differ in their
motion models and path inputs. Studio reports 31m 13s for the Benchy
model. None of these times measure printer performance.

**Check limits** passed on both models with automatic bridges, forced X
bridges, bridges off and the older cutting plane with bridges off. The
deposition and travel totals, per-layer metrics, retraction counts and
sampled XY paths were unchanged from the runs without feature limits.
The forced direction still leaves 99 Benchy spans without projected contact.
The controller check covers the command stream independently of that
geometry check. Tests alter the emitted setup, approach and model commands
while holding paths and feeds constant. Editing only a shutdown comment
reuses **Check limits**, **Check X1C** and **Check flow**.

## X1C procedure comparison

The original startup measured the compensated contact paths alone.
Studio's [leveling projection](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L1834-L1852)
also includes the full XY bounds of every model. The change to **Print facts**
corrected the probe command without changing any model paths.

| Model | Previous leveling size | Current and Studio size | Current and Studio origin |
|---|---:|---:|---:|
| 3DBenchy | 38.691 × 15.898 mm | 60.001 × 31.004 mm | 97.9995, 112.498 mm |
| 20 × 20 × 5 mm block | 19.7 × 19.7 mm | 20 × 20 mm | 118, 118 mm |

On both models, command 182 of the startup procedure (`G29 A`) was the only
difference in the scheduled hooks. After correcting the projection, the
comparison found zero differing commands in the four groups below. It
ignores whitespace, comments and the `M73 P` time estimates inserted by each slicer.

| Compared executable commands | 3DBenchy | Block |
|---|---:|---:|
| Machine startup | 514 | 514 |
| Filament startup | 2 | 2 |
| Layer progress and notification pairs | 480 | 50 |
| Filament and machine shutdown | 63 | 63 |
| **Total** | **1,059** | **629** |

The **Check X1C** stage also passed eight startup flag assignments and both
shutdown recording choices for each model. Some assignments follow the
same path because calibration success is read only when calibration runs.
The conditional tests remove a wait on one path and fan shutdown on
another. Both omissions leave the expected state in linear replay alone.
The new check catches them. An edit appending a shutdown comment reused
the procedure audit and the model flow audit on both jobs.

The table covers scheduled procedures only. Recovery, detection and
time-lapse controls outside those hooks still differ. Our default
time-lapse hook is disabled. The interpreter still reports 440
unknown command effects on Benchy, including 240 layer notifications and
one capture-end notification. Their syntax and order are checked here.
Proprietary firmware behavior, the delivery format and hardware remain
unverified. Keep these listings offline.

## Deck assignment and bridges

These runs use the same STL and plate G-code as the earlier comparisons.
The first row retains the old rule for vertices exactly on the cutting
plane. The other local rows retain horizontal caps at that height. All
figures in the layer columns are millimetres of moving deposition filament.

| Plane rule | Bridges | Layer 38 | Layer 39 | Layer 43 | Model filament | Travel | Retractions |
|---|---|---:|---:|---:|---:|---:|---:|
| Above | Off | 52.76 | 56.56 | 28.92 | 3,288.21 mm | 39.03 m | 4,624 |
| Solid | Off | 21.84 | 56.54 | 60.91 | 3,291.01 mm | 39.00 m | 4,618 |
| Solid | Forced X | 21.84 | 98.63 | 60.91 | 3,400.23 mm | 39.48 m | 4,683 |
| **Solid** | **Automatic** | **21.84** | **98.44** | **60.91** | **3,391.27 mm** | **39.68 m** | **4,686** |
| Studio | Automatic | 26.56 | 99.13 | 71.72 | 3,848.94 mm | 30.13 m | 2,124 |

The solid rule puts the five dense deck layers at 39–43. Sampling every
tie from below also fixed the deck, but postponed the roof over the hull
lettering to layer 3. Classifying vertices of upward-facing caps separately
keeps that roof on layer 2, as in the Studio slice. This is a local rule
chosen from the measured paths. Studio's exact internal rule is unknown.

On layer 39 our automatic bridge contributes 85.73 mm against Studio's
85.00 mm. The 20 × 20 × 5 mm block uses 43.87 mm on its first layer
over sparse infill, compared with 32.76 mm without bridges and 43.95 mm
in Studio. The complete block uses 429.16 mm versus 445.90 mm. Tests also
exercise a beam over two piers and a stepped roof where consecutive
layers must avoid placing thick strands on previous bridges.

### Landing checks

The first direction-only pass marked narrow edge strips on 112 layers
as internal bridges. Filtering the seed areas, extending them toward
support and passing the actual remaining sparse area to the next layer
reduced repeated bridging on the cabin roof. The final slice has bridges
on 16 layers compared with 22 in Studio. The two slicers still disagree
on some spans, including those on layers 70–71.

An independent walk of the plan found 140 of 666 bridge rows without
projected contact at both ends before landing adjustment. The planner
trimmed 151 ends back to underlying sparse lines and omitted 11 loose
rows entirely in optional extensions. Both the comparison and the
**Check spans** stage found contact at both ends of all 655 remaining
rows and all 58 block rows. The forced-X control failed this check on
**99 of 605** Benchy rows despite passing command replay. **Validation**
reported one grouped warning. The measurements use the geometric overlap
of nominal round end caps with strokes on the layer below or earlier
walls of the same object. They do not measure bond strength or sag.

The largest net area discrepancy between the post-wall interior and
the sum of five polygon masks was 0.00526 mm² on Benchy and zero on
the block. No nonempty bridge mask lacked lines. These are aggregate
checks. They cannot establish continuous coverage of each island or the
remaining density inside optional extensions after trimming.

### Current limits

The full Benchy slice still uses **457.67 mm less model filament** than
Studio. There are 67,212 depositing moves over 104.14 m. Solid shells,
gap fill, sparse pattern and travel remain different. Travel and retractions
both increased relative to the previous local slice. The automatic case
passed replay of 77,159 spatial moves and 86,531 model commands with zero
machine warnings and a peak encoded flow of 21.00 mm³/s. Editing only a
shutdown comment reused 739 of 740 replay blocks and the viewer tags. There are still **440
unknown firmware effects**. Printer delivery and physical printability
remain unverified. These runs used no printer connection or hardware.

## Contact layer

The X1C process requests 0.15 mm of elephant-foot compensation. The two
local runs below differ only in this setting. Both use rounded beads,
15% overlap and a 0.50 mm first-layer line width. Distances are measured
on the emitted paths. The block is a 20 × 20 × 5 mm solid cuboid.

| First-layer measurement | Off | 0.15 mm | Studio |
|---|---:|---:|---:|
| Block outer centre from nominal edge | 0.250 mm | 0.400 mm | 0.400 mm |
| Block inner centre from nominal edge | 0.707 mm | 0.857 mm | 0.857 mm |
| Block filament | 32.89 mm | 32.35 mm | 31.87 mm |
| Benchy filament | 38.37 mm | 35.14 mm | 34.80 mm |
| Benchy deposition length | 1,030.11 mm | 943.32 mm | 945.14 mm |

Over the full Benchy, the corrected slice has 66,886 deposits, 102.98 m of
deposition, 39.03 m of travel, 4,624 retractions and 3,288.21 mm of model
filament. That leaves a **560.73 mm shortfall** against Studio. The first
layer is closer while the model total is farther away. The block uses
418.06 mm against Studio's 445.90 mm. Both local listings passed replay
and flow checks with zero machine warnings. Benchy had 76,415 spatial moves,
85,663 body commands, a peak encoded flow of 21.00 mm³/s and 442 unknown
firmware effects. These are offline checks only.

The compensation stage uses the original regions to identify where a
uniform inset would remove possible line centres. It protects those areas
locally. Regression cases cover holes, a thin island and a narrow neck.
The first-layer comparison does not establish that all fine hull lettering
survives or that a physical first layer will adhere.

## Rounded beads and flow checks

These four runs keep the 0.012 mm wall tolerance and shorter routing.
Overlap is the percentage of mean line spacing added to the fill boundary.
The Studio row uses its own path generator, including grid infill and arcs.

| Shape | Overlap | Depositing moves | Deposited path | Travel | Retractions | Model filament |
|---|---:|---:|---:|---:|---:|---:|
| Rectangular | 0% | 65,655 | 96.95 m | 37.73 m | 4,199 | 3,434.33 mm |
| Rectangular | 15% | 65,765 | 98.10 m | 37.85 m | 4,215 | 3,475.71 mm |
| Rounded | 0% | 66,771 | 101.85 m | 38.57 m | 4,546 | 3,252.30 mm |
| **Rounded** | **15%** | **66,913** | **103.07 m** | **39.03 m** | **4,616** | **3,291.44 mm** |
| Studio | 15% | 51,547 | 118.32 m | 30.13 m | 2,124 | 3,848.94 mm |

Filament per millimetre of path now closely matches the reference in
three comparable roles. Outer walls went from 0.034278 to 0.030780 mm
against Studio's 0.030782 mm. Inner walls use 0.033204 versus 0.033202 mm,
and sparse infill uses 0.033172 mm in both. The smaller pitch increases
line count, travel and retractions. Overlap adds 39.14 mm of filament
with rounded beads. Total model filament is now **557.50 mm below Studio**,
a larger shortfall than before.

The largest local deficits include layers 39 and 43 at 42.6 and 42.8 mm.
Studio attributes 237.6 mm to bridges, 170.8 mm to floating vertical
shells and 230.8 mm to gap infill across the model. Our slicer lacks these
distinct roles and uses top and bottom skin for some of the same regions.
These category totals cannot be summed to infer a missing volume. The
next comparison needs to separate unsupported spans from supported skin.

A second control used a solid 20 × 20 × 5 mm block at the same settings.
Above the first layer, the outer and inner centres are 0.210 and 0.602 mm
from the edge in both slices. First-layer spacing is 0.457 mm in both,
but our first wall centre lies at 0.250 mm versus Studio's 0.400 mm with
first-layer compensation. Our model uses 418.60 mm of filament against
445.90 mm. Studio bridges the first solid layer over sparse fill on layer 21.

Before the feed correction, the nominal flow stayed within 21 mm³/s but
the six-decimal E commands implied up to **21.524284 mm³/s** on short moves.
With the correction, the independent geometric check measured peaks of
20.999999 mm³/s nominal and 21.000000 mm³/s encoded, with at most 0.500 nm
cumulative filament error. It checked 76,451 spatial moves. Full replay
checked 85,683 model commands and reported zero errors and **442 unknown
firmware effects**. Editing only a shutdown comment reused 724 of 725
replay blocks and the complete flow check. All eight local slices had
zero replay errors. This verifies offline model commands. Machine-specific
effects and print delivery remain unverified. No file was sent to a printer.

## First X1C iteration after 4D.4

The same reference file and STL were reused for four runs. Each run used
the new speed settings and purge-to-model transfer. The switches below
isolate the effects of wall simplification and local path order.

| Wall tolerance | Path order | Depositing moves | Under 0.1 mm | Travel | Retractions | Filament |
|---|---|---:|---:|---:|---:|---:|
| Off | Scanlines | 334,522 | 197,347 | 62.92 m | 5,281 | 3,434.82 mm |
| 0.012 mm | Scanlines | 65,655 | 6,029 | 62.92 m | 5,281 | 3,434.33 mm |
| Off | Shorter travel | 334,522 | 197,347 | 37.73 m | 4,199 | 3,434.82 mm |
| **0.012 mm** | **Shorter travel** | **65,655** | **6,029** | **37.73 m** | **4,199** | **3,434.33 mm** |
| Studio reference | Studio | 51,547 | 5,085 | 30.13 m | 2,124 | 3,848.94 mm |

The imported resolution reduced 327,767 wall segments to 58,900. An
independent walk of the original vertices measured a maximum deviation of
12.0 µm from the retained chords. This bounds the change to the original
wall paths. It does not measure dimensional accuracy against the mesh or
the printed part. Shorter routing saved 25.19 m of travel and 1,082
retractions at either resolution. Deposited length and total filament
were unchanged to six decimal places when switching order.

Both listings request 50 mm/s on first-layer inner and outer walls and
105 mm/s for bottom fill. Our other first-layer skin paths use 50 mm/s.
Both retract 0.8 mm at 30 mm/s after the purge, raise Z from 0.2 to 0.4 mm,
travel in XY, return to 0.2 mm and restore the filament. Our vertical moves
explicitly request the printer's 20 mm/s Z limit. Studio carries a
500 mm/s feed through these moves. The two slices start at different seams.

The rectangular, zero-overlap replay checked 74,130 XYZ moves and 82,528 body commands.
It reported zero errors and **442 unknown firmware effects**. An unchanged
evaluation reused all 706 replay blocks. Editing just a shutdown comment
reused 705. Changing the lift in a test listing while preserving its final
position and net extrusion triggered the independent approach check.

This is still an offline preview. Material placement, bridge and gap fill,
bead shape and line spacing, acceleration commands, vendor procedures and
file compatibility need further work. For example, the average outer wall
uses 0.03428 mm of filament per millimetre of path here versus 0.03078 mm
in Studio, even though our total model filament is lower. Adjusting the
global extrusion multiplier to match that total would increase this
discrepancy. No output was sent to a printer.

## 4D.4 baseline at `4ec7628`

The measurements below describe the original comparison before the changes
above. The control runs reproduce the same model geometry with resolution
disabled and scanline order selected.

| Measured quantity | Our slice | Bambu Studio | Studio with arc fitting off |
|---|---:|---:|---:|
| Filament during moving deposition | 3,434.82 mm | 3,848.94 mm | 3,849.75 mm |
| Deposited path | 96.96 m | 118.32 m | 118.37 m |
| Travel | 62.92 m | 30.13 m | 30.50 m |
| Retraction episodes | 5,281 | 2,124 | 2,163 |
| Depositing moves | 334,522 | 51,547 | 80,075 |
| Depositing arcs | 0 | 10,704 | 0 |
| Depositing moves below 0.1 mm | 197,347 | 5,085 | 4,833 |

The [comparison example](../crates/profiles/examples/compare_x1c.rs)
counts positive E on moving paths and excludes startup, shutdown and
stationary primes. Studio's 3,958.65 mm file header uses a different scope.
No model motion had an unresolved length or a malformed line. Both listings
contain firmware commands outside the interpreter's scope. The numbers are
commanded paths under linear replay. No physical print was attempted.

## Why the original deck was one layer apart

The STL has a broad horizontal face at Z = 8.500 mm. This is the centre
of layer 43, whose top is 8.600 mm. The original [mesh intersection rule](../crates/mesh/src/slice.rs#L241)
excluded triangles that end exactly on the cutting plane. On the original
mesh our five deck skin layers were 38–42. Studio produces a bridge, three
internal solid layers and a top surface on layers 39–43.

I changed only the Z coordinate of vertices at exactly 8.500 mm in two
temporary copies of the STL, keeping all process settings fixed.

| Test | First dense deck layer | Last dense deck layer | Filament on layer 43 |
|---|---:|---:|---:|
| Our original | 38 | 42 | 30.2 mm |
| Ours with the deck raised 0.001 mm | 39 | 43 | 61.6 mm |
| Studio original | 39 | 43 | 71.7 mm |
| Studio with the deck lowered 0.001 mm | 38 | 42 | 35.8 mm |

This isolates the layer assignment difference at the cutting plane. It does
not identify Studio's internal rounding or tie-breaking implementation.
That experiment kept the geometry kernel unchanged. The new comparison
above uses the original STL with an explicit vertex ownership policy.

## Other differences

- **Walls** account for 197,190 of our 197,347 very short deposits.
  Our wall paths use 327,767 moves for about 64 m. Studio's inner, outer
  and overhang walls use 30,212 moves for about 63 m. Disabling arc fitting
  alone still leaves a 4.18× difference in overall depositing move count.
  The new iteration measures the effect of simplifying wall polylines
  separately from arc fitting.
- **Solid regions and bridges** explain the largest local discrepancies.
  At layer 39 (7.8 mm), Studio assigns 85.0 mm of filament to bridges.
  Our slice assigns 40.6 mm to top skin and has no separate bridge role.
  At layer 43 (8.6 mm), Studio assigns 52.0 mm to top surface and ours
  assigns 1.7 mm to top skin. Total deposited filament differs by roughly
  41.5 mm on each of those layers. The feature categories differ, so a
  category total alone cannot establish missing material at a given point.
- **Sparse infill** uses 526.6 mm here and 531.6 mm in Studio. Our lines
  alternate direction across layers. Studio uses grid infill. The total
  material is close even though their coverage differs on individual layers.
- **Travel and retraction** are substantially higher here. The local
  planner orders walls by depth, then alternates scanline direction within
  each fill type. The shorter route above changes path order and fill
  direction without depositing extra connections between adjacent lines.

Our motion estimate was 22 min 23 s. Studio reported 31 min 13 s for the
model and 38 min 29 s overall. The estimators handle machine operations
and motion differently. These times do not establish a print speed advantage.

## Reproduction

The STL had SHA-256 digest
`6ab57f1c3f8e86bc3cbd302c6fa6270acf06277c6335454e922419c25d42e97e`.
Use the [README instructions](../README.md#comparing-a-reference-slice) and
run the example on the Studio plate G-code. For the control, change only
`enable_arc_fitting` to `0` in a copy of the Studio process preset and
slice again. The test excluded printer uploads, AMS changes and supports.

The Studio plate G-code with arc fitting on had SHA-256 digest
`3669c4d494838943924b2767901347bbb6a69aa29a363a63dbef14d8ea43696c`.
Use that reference for the local runs. With no switches the comparison
uses automatic bridges. Set `SLICER_COMPARE_BRIDGE_X=1` for the control
or `SLICER_COMPARE_NO_BRIDGES=1` to skip the bridge stages.
`SLICER_COMPARE_BELOW=1` selects the intermediate all-below experiment.
Use `SLICER_COMPARE_ABOVE=1` together with `SLICER_COMPARE_NO_BRIDGES=1`
for the earlier results below the bridge section.
Toggle `SLICER_COMPARE_NO_FOOT=1`
for the contact-layer comparison. Keep it set for all historical runs.
Vary `SLICER_COMPARE_RECTANGULAR=1` and `SLICER_COMPARE_NO_OVERLAP=1`
independently for the bead table. Keep both set for the historical
geometry and routing comparison.
Set `SLICER_COMPARE_RAW_WALLS=1` to disable simplification and
`SLICER_COMPARE_SCANLINES=1` to disable shorter routing.
`SLICER_COMPARE_CACHE=1` reports reuse on stderr.

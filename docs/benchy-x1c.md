# 3DBenchy on the X1 Carbon

The same upright, unscaled 225,706-triangle STL was sliced here and with
Bambu Studio 02.09.02.62 using its [command line](https://github.com/bambulab/BambuStudio/wiki/Command-Line-Usage).
Both runs used the installed X1 Carbon 0.4 mm nozzle, 0.20 mm Standard and
Bambu PLA Basic presets, textured PEI, two classic walls, 15% sparse infill,
five top layers and three bottom layers. Both produced 240 layers ending at
48 mm. The Y midpoint of deposited endpoints is now 126 mm in both files.

The [reference tool](../scripts/reference-x1c.py) rebuilds the comparison
listing offline with the installed macOS Studio app. Start with the same
STL and a new output path.

```sh
python3 scripts/reference-x1c.py --stl ~/Downloads/3DBenchy.stl target/reference/plate_1.gcode
SLICER_COMPARE_GEOMETRY=1 \
  cargo run --locked --offline -p profiles --example compare_x1c -- \
  ~/Downloads/3DBenchy.stl target/reference/plate_1.gcode 20 46 70 188
```

The sections below describe earlier versions, when **Shorter travel** was the
default and `SLICER_COMPARE_STUDIO_ROUTING=1` selected **Studio**. Now the
imported process does, and `SLICER_COMPARE_SHORTER=1` selects the other. The
[current state](studio-parity.md#state) covers this model too.

The script pins the application version, input hash and regenerated
listing hash. It uses inner walls first and 0° rectilinear infill
(`zig-zag` in the profile). With an archived copy of that listing,
use `--reference FILE` in place of `--stl FILE` to validate and copy
without calling Studio. The original build directory disappeared
during verification. Its listing had no recorded byte digest. The
regenerated file matches all four recorded body totals to their full
reported precision. Three independent generations produced the pinned
bytes. A further generation reversed a floating shell on layer 187,
adding 1.781 mm of travel. The script rejects a nonmatching listing.
The benchmark reader and the slicing pipeline never read this hash.

## Local G-code export

The [desktop and CLI exporter](../README.md#local-x1-carbon-g-code-export)
produce a standalone X1C `.gcode` file. Bambu Studio 02.09.02.62 on
macOS opened the earlier direct-travel file in Preview. It displayed the hull, cabin,
roof, chimney and front purge lines, with the layer slider spanning 1 at
0.20 mm to 240 at 48.00 mm.

### Native seam contours and directed bridge groups

The [geometry and cache checks](x1c-validation.md#native-seam-contours-and-directed-bridge-groups)
use the archived Studio 02.09.02.62 listing and both X1C routes. The
previous column is the [expanded boundary run](#sampling-the-expanded-bridge-boundary).
Both builds use the Studio routing policy here. Each comparison matches
all 240 physical heights and measures the generated text independently
of the plan. The last two columns sum the absolute differences at each
height before cancellation between layers.

| Model only | Studio | Previous | Current | Previous absolute | Current absolute |
| --- | ---: | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,052.251 | 119,032.607 | 119,032.416 | 101.250 | 98.939 |
| Filament, mm | 3,861.360 | 3,859.615 | 3,859.590 | 3.493 | 3.374 |
| Travel, mm | 28,730.056 | 28,737.457 | 28,657.471 | 1,249.995 | 1,157.540 |
| Retraction pairs | 2,199 | 2,245 | 2,237 | 84 | 80 |

All four absolute errors decreased. The signed differences are now
−19.835 mm of extrusion, −1.769934 mm of filament, −72.585 mm of
travel and +38 pairs. Only the net pair count moved closer. The shorter
routing policy travels 27,740.238 mm with 2,169 pairs. The independent
reader found the same 137,583 deposits under both policies, including
1,526 bridge moves with no missed contacts or detached layers.

Nominal bead overlap rose from **99.858961% to 99.861521%**. The union
of the two listings differs by **66.226 mm²**, down from 67.451 mm².
Of this, 27.471 mm² appears only in our listing and 38.755 mm² only
in Studio’s. An additional 0.823 mm² is covered by different roles.
The reader compares the union on each height before adding areas.
Feature footprints can overlap. Their differences do not sum to the
overall result. The signed lengths below are ours minus Studio.

| Feature | Previous difference, mm² | Current difference, mm² | Path, mm | Filament, mm |
| --- | ---: | ---: | ---: | ---: |
| Outer wall | 48.341 | 47.967 | −6.940 | −0.212777 |
| Inner wall | 24.417 | 24.000 | −1.405 | −0.045010 |
| Overhang wall | 3.132 | 3.132 | +5.717 | +0.189841 |
| Gap infill | 13.460 | 12.844 | −4.218 | −0.158755 |
| Sparse infill | 20.092 | 20.092 | −27.133 | −0.899773 |
| Internal solid infill | 19.646 | 19.023 | +4.902 | +0.104754 |
| Floating vertical shell | 21.476 | 21.475 | +28.952 | +0.401363 |
| Bridge | 13.352 | 11.799 | −18.504 | −1.102040 |
| Bottom surface | 2.467 | 1.983 | −1.567 | −0.061301 |
| Top surface | 1.102 | 1.102 | +0.362 | +0.013764 |

**Where the changes matter**

- Layer 1 keeps the compensated section through the Classic offsets.
  Its differing footprint fell from 1.156 to 0.687 mm² and excess
  travel fell from 24.254 to 9.373 mm.
- On layer 2, allowing a short descending shoulder in the narrow-band
  skeleton removes a 0.222 mm solid spur. The changed endpoint set
  affects both this layer and the next. The summed absolute travel
  difference on layers 2–3 fell from 96.837 to 24.474 mm. The small
  separate Studio bridge at line 3244 is still missing.
- Separately, subtracting earlier directed bridge groups with Studio’s
  margin reduced layer 2 bridge disagreement from 1.304 to 0.767 mm².
  The change by itself cost 0.079 mm of travel and made the net
  filament deficit 0.043 mm larger. It changes row spacing before
  routing, with the same landing requirements.
- On layers 160, 161 and 172 the four through-spans now use the
  direction of the unrounded edges. Combined bridge disagreement fell
  from 1.065 to 0.050 mm². On layer 172 an altered exit sends the
  router to another gap first. Travel there is 17.013 mm longer than
  Studio’s despite the better footprint.

**Remaining differences**

Our direct XY spans are 186.138 mm shorter. Moving departure points
after wiping adds 66.223 mm, wipes add 13.215 mm, vertical motion
adds 18.400 mm and other detours add 15.715 mm. We travel farther on
94 layers and less on 146. The largest differences are on layers 33
(+58.058 mm), 80 (+58.002 mm), 73 (−42.103 mm), 94 (−41.521 mm) and
76 (−40.138 mm). Layers 76–116 account for 584.068 mm of absolute
travel error and 24 net extra pairs.

There are 5,652 transfers against 5,625. Pairing directed transfers
one to one on the same source and destination layers within 50 µm
at both ends matches 4,646. Three of these differ in retraction
count. Studio retracts twice across the first layer change and once
more on layer 144, while our layer 55 gap exit retracts once more.
The other transfers account for **+39 pairs**. A change to the
distance threshold alone cannot reproduce those endpoints.

The [existing contact and clearance limits](#sampling-the-expanded-bridge-boundary)
still account for large local differences. Layers 20, 39 and 70
contribute 9.340 mm² of bridge disagreement, including seven corners
where copying the Studio return would leave our path unsupported.
Six layers with split sparse returns contribute 14.534 mm² of sparse
disagreement. Six layers with transverse shell replacements contribute
10.702 mm² of shell disagreement. These figures include all differences
in that feature on the named layers. Every layer still differs.

### Sampling the expanded bridge boundary

After [checking both inputs to the direction vote](x1c-validation.md#sampling-the-expanded-bridge-boundary),
the two Benchy listings reproduced the bytes from the [top link comparison](#short-links-within-a-top-pass).
None of the 372 samples met both conditions for a higher-precision
vote on this model. The correction takes effect on other parts,
including the stepped rib.

The net travel difference combines five terms. Our direct XY spans
are 139.803 mm shorter. Shifts of the departure point after wiping
add 90.127 mm, wipes add 27.176 mm, vertical motion adds 21.600 mm
and remaining detours add 8.300 mm. We travel farther on 93 layers
and less on 147. The largest positive errors occur on layers 2
(+64.804 mm), 80 (+57.972 mm) and 33 (+51.079 mm).

Every layer has some footprint difference. The following groups
locate large residuals on layers with known path changes. The areas
include all differences for that feature on those layers, including
smaller discrepancies unrelated to the named change.

| Feature and decision | Physical layers | Differing area, mm² | Feature total, mm² | Path difference on these layers, mm |
| --- | --- | ---: | ---: | ---: |
| [Bridge turn landing](#remaining-bridge-contact-difference) | 20, 39, 70 | 9.340 | 13.352 | −20.005 |
| [Sparse return clearance](x1c-validation.md#clearance-and-kernel-controls) | 28, 29, 30, 33, 35, 37 | 14.534 | 20.092 | −27.294 |
| [Transverse shell replacement](../crates/slicer/src/solid/concentric.rs) | 73, 75, 77, 79, 83, 87 | 10.702 | 21.476 | +24.288 |

A sparse return on layer 33 clears the original wall by 339.887 µm.
After fitting, the printed paths have 332.468 µm separation against
the 334 µm minimum. Elsewhere on that layer, a straight simplification
omits a 37 µm step. Comparing the paths at corresponding fractions
of length gives 50.917 µm of separation against the 40 µm limit.
We keep the split return and the original step. On layers 75 and 79 Studio's
long floating spans exceed the 14 mm export limit even counting any
positive bead overlap as support.

Three residuals illustrate how small upstream differences persist.

- On layer 36 a sparse turn changes direction when one intersection
  shifts by 10 nm during Z centering. With the same centred input a
  separate replay of Studio's offsets and contour walk takes our turn.
  The listing omits the original mesh cut. This evidence does not
  establish a different tie rule.
- On layer 55 a 2 mm sample along a gap-to-solid transfer is 442.94 µm
  from our printable wall. A reconstruction of the retained native
  chord puts it about 450.12 µm away, across the 450 µm proximity
  threshold. Studio [uses the retained paths](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode/RetractWhenCrossingPerimeters.cpp#L32-L39).
- On layer 144 the printed wall-to-gap distance is 999.865 µm. A
  plausible reconstruction of the unrounded endpoints gives 1,000.093 µm.
  The G-code alone cannot resolve those endpoints. The 1 mm threshold
  and all collision checks remain in force.

### Short links within a top pass

The [top pass checks](x1c-validation.md#short-links-within-a-top-pass)
use the same 240 layers and the same archived Studio listing. A short
move between adjacent top rows can now keep the top feed without
retracting. It deposits no material. The [feature breakdown](#centred-xy-sections-and-seam-contours)
is unchanged, including **99.858961%** footprint overlap and **67.451 mm²**
of differing area. The bridge role differs by **13.352 mm²**. Feature
areas can overlap.

| Studio routing | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,032.607 | 119,052.251 | −19.644 | 101.250 |
| Filament, mm | 3,859.615141 | 3,861.360010 | −1.744869 | 3.493425 |
| Travel, mm | 28,737.457 | 28,730.056 | +7.401 | 1,249.995 |
| Retraction pairs | 2,245 | 2,199 | +46 | 84 |

Of 1,299 links, seven reach the 1 mm retraction threshold. Two already
qualified for the infill exception. The five others remove two pairs
on layer 43, one on 78 and two on 103. Travel falls by 15.839 mm.
The shorter routing policy uses 27,789.526 mm and 2,176 pairs. Its
absolute layer errors are 3,774.301 mm and 287 pairs.

| Physical layers | Net travel, mm | Absolute travel error, mm | Net pairs | Absolute pair error |
| --- | ---: | ---: | ---: | ---: |
| 1–75 | +70.100 | 486.195 | +18 | 36 |
| 76–116 | −37.125 | 585.560 | +26 | 40 |
| 117–240 | −25.574 | 178.240 | +2 | 8 |

The signed totals conceal different routes. Comparing consecutive
extrusion runs on the same pair of physical layers gives 5,656 transfers
here and 5,625 in Studio. A one-to-one match of directed endpoints within
0.05 mm pairs 4,479 transfers. Only two disagree on retraction. We
retract from gap to solid infill on layer 55, and Studio retracts from
outer wall to gap on layer 144. The effects cancel. The 46 extra pairs
come from the remaining transfers. On layers 76–97 alone, following one
unmatched inner-to-outer wall transition per layer and the transfer that
follows it gives 27 pairs here and three in Studio.

The same-layer count can also be reconstructed directly. We cross the
threshold 2,342 times and skip 336. Studio crosses it 2,310 times,
skips 352 and retracts once just below the threshold at listing
precision. That gives 2,006 against 1,959. The 239 layer changes
account for another 239 against 240.

### Centred XY sections and seam contours

The [geometry and cache controls](x1c-validation.md#centred-xy-sections-and-seam-contours)
use the same 240 physical layers and pinned Studio listing. The table
compares the deposited model paths and the moves between them. The
last column sums absolute differences on each layer, counting incoming
travel and retractions on the destination layer.

| Studio routing | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,032.607 | 119,052.251 | −19.644 | 101.250 |
| Filament, mm | 3,859.615141 | 3,861.360010 | −1.744869 | 3.493425 |
| Travel, mm | 28,753.296 | 28,730.056 | +23.240 | 1,252.557 |
| Retraction pairs | 2,250 | 2,199 | +51 | 89 |

The deposited footprint overlaps Studio by **99.858961%** intersection
over union. The symmetric difference fell from 73.820 to **67.451 mm²**.
Of this, 28.334 mm² appears only here and 39.117 mm² only in Studio.
Another 0.839 mm² of shared material has different labels. Footprint
error fell on 194 layers and rose on 46. The largest increase was
0.369 mm² on layer 2. Absolute errors by layer and feature total
119.115 mm of path and 4.178551 mm of filament. Features can overlap.

| Feature | Intersection over union, % | Difference, mm² | Path error, mm | Filament error, mm |
| --- | ---: | ---: | ---: | ---: |
| Bottom surface | 98.7235 | 2.467 | −3.009 | −0.112404 |
| Bridge | 99.3183 | 13.352 | −18.286 | −1.058078 |
| Floating vertical shell | 98.9811 | 21.476 | +28.951 | +0.401327 |
| Gap infill | 99.6073 | 13.460 | −3.869 | −0.156450 |
| Inner wall | 99.8178 | 24.417 | −1.389 | −0.044372 |
| Internal solid infill | 99.6868 | 19.646 | +5.934 | +0.133364 |
| Outer wall | 99.6472 | 48.341 | −6.920 | −0.212067 |
| Overhang wall | 96.8786 | 3.132 | +5.717 | +0.189841 |
| Sparse infill | 99.7326 | 20.092 | −27.133 | −0.899763 |
| Top surface | 99.9488 | 1.102 | +0.361 | +0.013733 |

The smaller net travel gap conceals offsetting changes. Aligned seams
move between the two ends of the paired walls on the bow. At layer
76 the route travels 172.430 mm against 212.614 mm in Studio. Four
layers later the figures are 210.259 and 152.287 mm. Across layers
76–116 the absolute travel error rose from 172.133 to 581.363 mm.
That range contributes −28.045 mm of net travel and 29 extra pairs.

| Physical layers | Net travel, mm | Absolute travel error, mm | Net pairs | Absolute pair error |
| --- | ---: | ---: | ---: | ---: |
| 1–75 | +76.859 | 492.954 | +20 | 38 |
| 76–116 | −28.045 | 581.363 | +29 | 43 |
| 117–240 | −25.574 | 178.240 | +2 | 8 |

Layer 20 accounts for 7.227 mm² of bridge disagreement and 16.191 mm
of missing bridge path. The [landing test](#remaining-bridge-contact-difference)
still excludes seven interior turns in Studio's reference. The two
local routes deposited the same 137,648 segments. Both independent
readers verified the listings. All 1,525 bridge moves passed contact
checks, with no detached or excessive cantilever layers. **Shorter**
routing traveled 27,805.365 mm with 2,181 pairs. A shutdown template
edit reused all 240 layers of closing, fitted walls, seam contours,
seam scores, bridge areas and bridge rows, plus the object alignment.

### Shared edges in bridge candidates

The [candidate intersection](x1c-validation.md#shared-edges-in-bridge-candidates)
changes the placement of direction samples on some slotted and inclined
parts. Both Benchy listings are byte-identical to their respective
previous builds. The [full measurements below](#constructing-bridges-from-the-sparse-lattice)
still apply, including the 13.350 mm² of bridge disagreement and 22
extra retraction pairs with Studio routing.

### Constructing bridges from the sparse lattice

The [source and control replays](x1c-validation.md#constructing-bridges-from-the-sparse-lattice)
cover the change to clipping lower guides before expanding the bridge.
Both listing readers use the original 240 layers and the same Studio
reference. Distances below exclude machine procedures.

| Studio routing | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,033.726 | 119,052.251 | −18.525 | 98.960 |
| Filament, mm | 3,859.624443 | 3,861.360010 | −1.735567 | 3.443037 |
| Travel, mm | 28,805.813 | 28,730.056 | +75.757 | 844.819 |
| Retraction pairs | 2,221 | 2,199 | +22 | 58 |

Footprint intersection over union is **99.845654%**. The symmetric
difference of **73.820 mm²** comprises 31.378 mm² only here and
42.442 mm² only in Studio. Shared material assigned different features
totals 0.861 mm². Absolute errors per physical layer and feature sum to
116.686 mm of path and 4.109029 mm of filament. Features can overlap.

| Feature | Intersection over union, % | Difference, mm² | Path error, mm | Filament error, mm |
| --- | ---: | ---: | ---: | ---: |
| Bottom surface | 99.0645 | 1.804 | −1.519 | −0.059069 |
| Bridge | 99.3183 | 13.350 | −18.725 | −1.101123 |
| Floating vertical shell | 98.9771 | 21.561 | +28.415 | +0.401264 |
| Gap infill | 99.5240 | 16.324 | −4.789 | −0.166314 |
| Inner wall | 99.7522 | 33.224 | −1.380 | −0.043844 |
| Internal solid infill | 99.6851 | 19.753 | +7.490 | +0.143165 |
| Outer wall | 99.5854 | 56.825 | −6.881 | −0.210823 |
| Overhang wall | 96.8404 | 3.170 | +5.698 | +0.189211 |
| Sparse infill | 99.7288 | 20.377 | −27.184 | −0.901423 |
| Top surface | 99.9361 | 1.376 | +0.350 | +0.013389 |

Relative to [the previous fit](#internal-bridge-row-precision), seven
layer footprints improved and eight worsened. A changed bank also
affects the rim and residual sparse fill below. The overall difference
fell by 0.0013 mm². Bridge difference rose by 0.0059 mm². Layer 20
still accounts for 7.218 mm² of bridge disagreement and 16.196 mm of
the path deficit. Matching the unsupported Studio turns on that
layer would fail the existing contact check.

Both routes deposited the same 137,763 segments. All 1,526 bridge
moves passed contact checks. No layer was detached or exceeded the
cantilever limit. Default **Shorter** routing traveled 27,622.884 mm
with 2,159 pairs. Both **Bridge rows** calculations and **Bridge
areas** reused all 240 layers on a shutdown template edit.

The two routes have identical footprints for every feature and layer
and identical total filament. Reordering changes which role receives
the last decimal places of extrusion. The largest difference in a
feature's filament total is 0.000024 mm for internal solid infill.
The Studio route's net travel difference combines 460.288 mm of
extra travel and 384.531 mm less on other layers. The largest positive
errors are on layers 2 (+64.191 mm) and 33 (+57.957 mm).

### Internal bridge row precision

The [row fitting controls](x1c-validation.md#internal-bridge-row-precision)
keep the 10 nm boundary after clipping a span to printable fill and
settling ownership. The only paths that changed were internal bridges.
Printed width, filament and travel below come from the independent
listing comparison on the original 240 physical layers.

| Studio routing | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,033.811 | 119,052.251 | −18.440 | 99.021 |
| Filament, mm | 3,859.629587 | 3,861.360010 | −1.730423 | 3.442941 |
| Travel, mm | 28,805.815 | 28,730.056 | +75.760 | 844.814 |
| Retraction pairs | 2,221 | 2,199 | +22 | 58 |

Footprint intersection over union is **99.845652%**. The symmetric
difference of **73.821 mm²** comprises 31.400 mm² only here and
42.421 mm² only in Studio. Shared material assigned different features
totals 0.857 mm². The per-layer, per-feature absolute errors sum to
116.708 mm of path and 4.109331 mm of filament. Regions of different
features can overlap, so their footprint errors do not add up to the
overall difference.

| Feature | Intersection over union, % | Difference, mm² | Path error, mm | Filament error, mm |
| --- | ---: | ---: | ---: | ---: |
| Bottom surface | 99.0645 | 1.804 | −1.519 | −0.059069 |
| Bridge | 99.3187 | 13.344 | −18.640 | −1.096766 |
| Floating vertical shell | 98.9771 | 21.560 | +28.422 | +0.401483 |
| Gap infill | 99.5240 | 16.324 | −4.789 | −0.166306 |
| Inner wall | 99.7522 | 33.224 | −1.380 | −0.043850 |
| Internal solid infill | 99.6851 | 19.752 | +7.494 | +0.144133 |
| Outer wall | 99.5854 | 56.825 | −6.881 | −0.210821 |
| Overhang wall | 96.8404 | 3.170 | +5.698 | +0.189211 |
| Sparse infill | 99.7286 | 20.392 | −27.196 | −0.901821 |
| Top surface | 99.9361 | 1.376 | +0.350 | +0.013383 |

Relative to [the previous build](#centered-cuts-hole-openings-and-wall-chords),
bridge difference fell from 13.378 to 13.344 mm² while the overall
difference rose by 0.022 mm². Overall footprints improved on six
layers, worsened on five and stayed identical on 229. On layer 195,
the right turns moved from X139.031 to X139.030 mm and the left turns
from X135.541 to X135.542 mm. Studio uses X139.031 and X135.542 mm.
The path difference went from +0.036 to −0.038 mm over 75 moves.

Layer 20 alone accounts for 7.224 mm² of bridge difference and
16.191 mm of missing extrusion distance. Replaying the pinned
rectilinear walk on the ten native rim vertices gives 26 moves over
129.140 mm before contact checks. Studio has 26 moves over 129.121 mm.
Our guarded path has 21 moves. Three of Studio's interior turns miss
the preceding sparse beads by 9.615, 295.615 and 122.615 µm using
either listing's lower strands. Changing the precision cannot explain
or remove those gaps. The sparse guides still enter construction on
the micrometre grid, a separate source of smaller errors.

Both routes deposited the same 137,768 segments. All 1,527 bridge
moves passed the contact check. No layer was detached or exceeded the
cantilever limit. Default **Shorter** routing traveled 27,622.883 mm
with 2,159 pairs. A shutdown template edit reused **Bridge areas**
and both **Bridge rows** calculations on all 240 layers.

### Centered cuts, hole openings and wall chords

The [source and cross-model checks](x1c-validation.md#centered-cuts-hole-openings-and-wall-chords)
cover the Z transform, ownership of horizontal faces, the opening used
to simplify a hole after gap fill and projection of fitted Classic arcs.
Both readers measured the same Studio listing on 240 physical layers.

| Studio routing | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,034.365 | 119,052.251 | −17.886 | 99.021 |
| Filament, mm | 3,859.657462 | 3,861.360010 | −1.702548 | 3.447844 |
| Travel, mm | 28,805.803 | 28,730.056 | +75.748 | 844.835 |
| Retraction pairs | 2,221 | 2,199 | +22 | 58 |

Footprint intersection over union is **99.845698%**. The symmetric
difference of **73.799 mm²** comprises 31.473 mm² only here and
42.326 mm² only in Studio. Shared material assigned different features
totals 0.860 mm². Features can overlap. Absolute errors by layer and
feature total 116.984 mm of path and 4.128680 mm of filament.

| Feature | Intersection over union, % | Difference, mm² | Path error, mm | Filament error, mm |
| --- | ---: | ---: | ---: | ---: |
| Bottom surface | 99.0645 | 1.804 | −1.519 | −0.059069 |
| Bridge | 99.3170 | 13.378 | −18.086 | −1.068885 |
| Floating vertical shell | 98.9771 | 21.560 | +28.422 | +0.401489 |
| Gap infill | 99.5240 | 16.324 | −4.789 | −0.166298 |
| Inner wall | 99.7522 | 33.224 | −1.380 | −0.043865 |
| Internal solid infill | 99.6851 | 19.752 | +7.494 | +0.144134 |
| Outer wall | 99.5854 | 56.825 | −6.881 | −0.210829 |
| Overhang wall | 96.8404 | 3.170 | +5.698 | +0.189213 |
| Sparse infill | 99.7286 | 20.392 | −27.196 | −0.901825 |
| Top surface | 99.9361 | 1.376 | +0.350 | +0.013387 |

Compared with [native band clipping and loop openings](#native-band-clipping-and-loop-openings),
98 layer footprints improved, 23 worsened and 119 stayed unchanged.
A few lost or changed sparse connections outweigh many smaller wall
improvements. Travel rose 58.955 mm. The new net error combines
460.292 mm of extra travel and 384.544 mm less travel on other layers.

| Cumulative changes | Footprint error, mm² | Path error, mm | Travel error, mm | Pair error |
| --- | ---: | ---: | ---: | ---: |
| Prior build | 71.121 | −10.236 | +16.793 | +19 |
| Refine wall chords | 72.542 | −18.178 | +65.705 | +20 |
| Restore hole openings | 72.542 | −18.178 | +65.705 | +20 |
| Center Z and sample ties from below | 73.799 | −17.886 | +75.748 | +22 |

The previous turns on layers 28 and 33 cleared the inner walls by
341.814 and 339.753 µm. On the new printed chords those distances
are 333.433 and 333.209 µm, below the required 334 µm. Layer 33
alone gained 41.290 mm of travel and one retraction. On layer 36 a
different neighboring pair connects. Both alternatives clear the
wall. This changes where the next layer starts. Travel counts on
the layer it reaches.

The independent bridge check found no missed contacts on our 1,527
moves. The same check on Studio's 1,498 moves found seven unsupported
interior turns affecting 13 moves on layers 20, 39 and 70. All of
Studio's free chain ends land. Layer 20 accounts for 7.249 mm² of
the bridge footprint difference and 16.153 mm of the path deficit.
Reproducing those exact turns against the same support would fail the
existing check. A contact check alone cannot predict printed quality.

Default **Shorter** routing traveled 27,622.889 mm with 2,159 pairs.
Both listings deposited the same 137,768 segments with no detached
or cantilever layers. A shutdown template edit reused all 240 layers
of Classic wall simplification, bridge rows, narrow strokes, solid
strokes, solid continuity and shell seams.

### Native band clipping and loop openings

The [band and loop controls](x1c-validation.md#native-band-clipping-and-loop-openings)
cover the original clipping boundary, junction positions, simplification
direction and the choice of seam on a closed solid. Both independent
listing readers used the same reference and 240 physical layers. Travel
and retractions belong to the destination layer.

| Studio routing | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,042.015 | 119,052.251 | −10.236 | 91.467 |
| Filament, mm | 3,859.908900 | 3,861.360010 | −1.451110 | 3.197846 |
| Travel, mm | 28,746.849 | 28,730.056 | +16.793 | 780.393 |
| Retraction pairs | 2,218 | 2,199 | +19 | 55 |

Footprint intersection over union is **99.851297%**. The symmetric
difference of **71.121 mm²** comprises 31.216 mm² only here and
39.905 mm² only in Studio. A further 0.895 mm² of shared material
differs in feature assignment. Features overlap, so their differences
do not sum to the overall figure.

| Feature | Intersection over union, % | Difference, mm² | Path error, mm | Filament error, mm |
| --- | ---: | ---: | ---: | ---: |
| Bottom surface | 99.0647 | 1.804 | −1.519 | −0.059064 |
| Bridge | 99.3170 | 13.377 | −18.087 | −1.068958 |
| Floating vertical shell | 98.9674 | 21.765 | +27.937 | +0.385854 |
| Gap infill | 99.5239 | 16.328 | −4.764 | −0.166027 |
| Inner wall | 99.7227 | 37.189 | −1.428 | −0.045419 |
| Internal solid infill | 99.6919 | 19.327 | +7.646 | +0.147005 |
| Outer wall | 99.5719 | 58.678 | −6.866 | −0.210373 |
| Overhang wall | 96.8327 | 3.178 | +5.700 | +0.189248 |
| Sparse infill | 99.8043 | 14.704 | −19.205 | −0.636752 |
| Top surface | 99.9361 | 1.376 | +0.350 | +0.013376 |

Compared with [native bridge rims and narrow bands](#native-bridge-rims-and-narrow-bands),
110 layer footprints improved, 42 worsened and 88 were unchanged.
Absolute extrusion and filament errors by layer rose slightly, even as
their net errors fell. Splitting each layer by feature gives absolute
errors of 109.715 mm of path and 3.879792 mm of filament.

Travel fell by 106.150 mm. Across the layers we travel 398.593 mm
farther on some and 381.800 mm less on others. The largest remaining
errors are +64.191 mm on layer 2 and −42.142 mm on layer 73. The
previously divergent openings on layers 82 and 91 now give closer
routes. Layer 195 went the other way and gained a retraction.

| Destination layer | Previous travel, mm | Current travel, mm | Studio travel, mm |
| --- | ---: | ---: | ---: |
| 82 | 178.787 | 157.758 | 157.836 |
| 91 | 154.145 | 142.483 | 143.817 |
| 195 | 112.017 | 92.002 | 110.198 |
| 198 | 87.510 | 64.021 | 64.378 |

Default **Shorter** routing traveled 27,600.578 mm with 2,157 pairs.
Both listings deposited the same 135,852 segments. Neither had detached
or cantilever layers, and all 1,527 bridge moves passed contact checks.
A shutdown template edit reused all 240 layers of narrow strokes, solid
strokes, solid continuity and shell seams.

### Native bridge rims and narrow bands

The [geometry controls and 84-part comparison](x1c-validation.md#native-bridge-rims-and-narrow-bands)
cover the Classic band boundary, bridge rim precision, wave cuts around holes
and the two insets used to connect fitted rows. All measurements below
use the two independently parsed model bodies and 240 physical layers.

| Studio routing | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,041.752 | 119,052.251 | −10.499 | 91.422 |
| Filament, mm | 3,859.899594 | 3,861.360010 | −1.460416 | 3.186306 |
| Travel, mm | 28,852.998 | 28,730.056 | +122.943 | 857.072 |
| Retraction pairs | 2,218 | 2,199 | +19 | 55 |

Footprint intersection over union is **99.849742%**. The symmetric
difference is **71.865 mm²**, including 31.628 mm² only here and
40.237 mm² only in Studio. Shared material with different feature
assignments totals 0.894 mm². Features can overlap.

| Feature | Intersection over union, % | Difference, mm² | Path error, mm | Filament error, mm |
| --- | ---: | ---: | ---: | ---: |
| Bottom surface | 99.0647 | 1.804 | −1.519 | −0.059064 |
| Bridge | 99.3170 | 13.377 | −18.087 | −1.068954 |
| Floating vertical shell | 98.9424 | 22.294 | +27.977 | +0.388252 |
| Gap infill | 99.5239 | 16.328 | −4.764 | −0.166046 |
| Inner wall | 99.7227 | 37.189 | −1.428 | −0.045426 |
| Internal solid infill | 99.6575 | 21.487 | +7.343 | +0.135284 |
| Outer wall | 99.5719 | 58.678 | −6.866 | −0.210361 |
| Overhang wall | 96.8327 | 3.178 | +5.700 | +0.189252 |
| Sparse infill | 99.8043 | 14.704 | −19.205 | −0.636752 |
| Top surface | 99.9361 | 1.376 | +0.350 | +0.013399 |

Against [bridge anchors and wave expansion](#bridge-anchors-and-wave-expansion),
99 layer footprints improved, 60 worsened and 81 stayed the same.
Absolute errors by layer and feature total 109.802 mm of extrusion and
3.887636 mm of filament. Travel increased by **53.347 mm**. Three layer
transitions explain 51.749 mm of that increase.

| Destination layer | Extra travel, mm | First observed change |
| --- | ---: | --- |
| 82 | +21.026 | An open floating centerline runs in the opposite direction. |
| 91 | +10.352 | A 1 µm shift changes which end of a loop is closer to the object center. |
| 195 | +20.371 | The solids now precede the top surface, as in Studio. |

Layer 195 moved closer to Studio, from 18.552 mm short to 1.819 mm long.
The tagged C++ chaining code reproduced the observed orders given the
loop starts. An identical route algorithm can still receive different
starts after junction generation and simplification.

Default **Shorter** routing traveled 27,663.311 mm with 2,157 pairs.
Both policies deposited the same 136,449 segments. Neither listing
had detached or cantilever layers. All 1,527 bridge moves passed
contact checks. A shutdown template edit reused all 240 layers of
narrow strokes, solid continuity and shell seams.

### Bridge anchors and wave expansion

The [geometry controls and 80-part results](x1c-validation.md#bridge-anchors-and-wave-expansion)
cover the changes to bridge rims, competing anchors, wave offsets and
narrow-solid classification. Both independent readers checked the saved
listings against the same physical layers and Studio reference.
**Studio routing** gives the following differences. Travel belongs to
the layer it reaches.

| Model body | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,041.704 | 119,052.251 | −10.547 | 90.934 |
| Filament, mm | 3,859.913213 | 3,861.360010 | −1.446797 | 3.172631 |
| Travel, mm | 28,799.652 | 28,730.056 | +69.596 | 844.215 |
| Retraction pairs | 2,219 | 2,199 | +20 | 56 |

The footprint intersection over union is **99.849633%**.
Disagreement totals **71.917 mm²**, with 31.695 mm² only here and
40.222 mm² only in Studio. Another 0.895 mm² of shared material differs
in feature assignment. Feature footprints can overlap.

| Feature | Intersection over union, % | Difference, mm² | Path error, mm | Filament error, mm |
| --- | ---: | ---: | ---: | ---: |
| Bottom surface | 99.0647 | 1.804 | −1.519 | −0.059064 |
| Bridge | 99.3170 | 13.377 | −18.087 | −1.068959 |
| Floating vertical shell | 98.9385 | 22.377 | +27.635 | +0.381848 |
| Gap infill | 99.5239 | 16.328 | −4.764 | −0.166066 |
| Inner wall | 99.7227 | 37.189 | −1.428 | −0.045438 |
| Internal solid infill | 99.6556 | 21.606 | +7.637 | +0.155335 |
| Outer wall | 99.5719 | 58.678 | −6.866 | −0.210338 |
| Overhang wall | 96.8327 | 3.178 | +5.700 | +0.189245 |
| Sparse infill | 99.8043 | 14.704 | −19.205 | −0.636754 |
| Top surface | 99.9361 | 1.376 | +0.350 | +0.013394 |

Relative to [air bridge spacing](#air-bridge-spacing), 18 physical
layers improved their overall footprint, five worsened and 217 stayed
the same. The largest improvements were on layers 38, 78 and 188.
Absolute errors by layer and feature total 109.685 mm of extrusion and
3.882673 mm of filament.

The total travel gap fell by 7.914 mm. Almost all of that comes from
**more cancellation**. Layer 78 went from 15.209 to 23.171 mm shorter
than Studio. The sum of absolute layer travel errors grew by 7.614 mm.
The biggest individual travel errors remain on layers 2 (+65.075 mm),
73 (−42.138 mm) and 3 (−32.034 mm).

Default **Shorter** routing traveled 27,636.594 mm with 2,157 pairs.
The two policies made identical deposits over 136,408 moves. Neither
listing had detached or cantilever layers. All 1,527 bridge moves
passed the independent contact check. Editing the shutdown template
reused all 240 layers of **Bridge candidates**, **Bridge areas**, both
**Bridge rows** stages, **Internal solids**, **Narrow strokes** and
**Order paths**.

### Air bridge spacing

The [anchor comparison](x1c-validation.md#air-bridge-spacing)
uses the pinned listing at all 240 physical heights. These numbers use
**Studio routing**. The final column adds the magnitudes of the signed
layer differences. Travel belongs to the destination layer.

| Model body | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,042.266 | 119,052.251 | −9.985 | 91.164 |
| Filament, mm | 3,859.912836 | 3,861.360010 | −1.447174 | 3.177808 |
| Travel, mm | 28,807.566 | 28,730.056 | +77.510 | 836.602 |
| Retraction pairs | 2,219 | 2,199 | +20 | 56 |

The footprint intersection over union is **99.849076%**. The difference
is **72.184 mm²**, comprising 31.799 mm² only here and 40.385 mm² only
in Studio. Another 0.900 mm² of shared material differs in feature
assignment. The individual feature areas can overlap.

| Feature | Intersection over union, % | Difference, mm² | Path error, mm | Filament error, mm |
| --- | ---: | ---: | ---: | ---: |
| Bottom surface | 99.0647 | 1.804 | −1.519 | −0.059064 |
| Bridge | 99.3158 | 13.402 | −17.921 | −1.063758 |
| Floating vertical shell | 98.9334 | 22.484 | +27.587 | +0.380412 |
| Gap infill | 99.5078 | 16.880 | −4.152 | −0.167478 |
| Inner wall | 99.7227 | 37.189 | −1.428 | −0.045436 |
| Internal solid infill | 99.6511 | 21.887 | +7.462 | +0.152475 |
| Outer wall | 99.5719 | 58.678 | −6.866 | −0.210351 |
| Overhang wall | 96.8327 | 3.178 | +5.700 | +0.189248 |
| Sparse infill | 99.8014 | 14.918 | −19.247 | −0.638174 |
| Top surface | 99.9349 | 1.401 | +0.401 | +0.014952 |

Across layer and feature pairs the absolute errors total 110.134 mm
of extrusion and 3.892644 mm of filament. Default **Shorter** routing
travels 27,630.606 mm with 2,156 retractions. Both policies made
136,430 deposit moves with identical material, no detached or
cantilever layers and 1,528 bridge moves with zero missed contacts.
A shutdown template edit reused all 240 layers of **Bridge candidates**, **Internal solids**,
**Bridge areas**, **Bridge rows**, **Narrow strokes** and **Order paths**.

Five footprints changed with the air spacing. On layer 2, disagreement
fell from 1.531 to 1.201 mm², including a change from 1.222 to 0.861 mm²
for bridges. Each of layers 159, 160, 161 and 184 changed by less
than 0.0003 mm². The full model uses 0.032 mm less filament, further
from Studio in total even though the absolute error by layer fell.

Both listings have 42 extrusion runs on layer 2. Studio still has a
separate 0.546 mm bridge fragment. We still have an extra 0.222 mm
solid stroke and a 0.361 mm stroke where Studio has 0.062 mm. The
final runs differ, so travel into layer 3 begins with 15.565 mm here
and 47.568 mm in Studio. Travel into layer 2 totals 242.108 mm here
and 177.037 mm in Studio.

### Solid grouping after bridge cuts

Before the air spacing change the [grouping pass](x1c-validation.md#solid-grouping-after-bridge-cuts)
gave 72.513 mm² footprint disagreement, 119,042.895 mm extruding,
3,859.944542 mm of filament, 28,807.588 mm travel and 2,219 pairs.

Only layers 2, 160, 184 and 187 changed their bead footprints. The
first three reflect the bridge cut. On layer 187 the support rim
for layer 188 gains 0.927 mm of floating shell. Its path now measures
138.506 mm against Studio's 139.001 mm. The footprint changes together
reduce disagreement by 0.035 mm² and add 2.220 mm of travel.
The [80-part comparison](x1c-validation.md#results-on-80-parts) records
the regressions and the checks that still prevent generating listings.

### Wall and sparse fitting on the section grid

We tested the [fitter and clipping operations](x1c-validation.md#arc-fitting-and-bridge-guide-order)
against the tagged C++ code on identical inputs, then [compared 70
other parts](x1c-validation.md#results-on-70-parts). The table uses
**Studio routing**. Positive differences mean our total exceeds the
pinned Studio listing. The last column sums the magnitudes of each
difference across 240 physical layers, assigning travel to its
destination layer.

| Model body | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,041.773 | 119,052.251 | −10.478 | 92.523 |
| Filament, mm | 3,859.914023 | 3,861.360010 | −1.445987 | 3.230335 |
| Travel, mm | 28,805.368 | 28,730.056 | +75.312 | 834.418 |
| Retraction pairs | 2,219 | 2,199 | +20 | 56 |

The footprint intersection over union is **99.848316%**. The
**72.548 mm²** of disagreement includes 32.106 mm² only here and
40.442 mm² only in Studio. Another 0.900 mm² of shared material differs
in feature assignment. Each row compares the footprint of just that
feature. The areas overlap.

| Feature | Intersection over union, % | Difference, mm² | Path error, mm | Filament error, mm |
| --- | ---: | ---: | ---: | ---: |
| Bottom surface | 99.0647 | 1.804 | −1.519 | −0.059064 |
| Bridge | 99.2975 | 13.762 | −17.609 | −1.043103 |
| Floating vertical shell | 98.9308 | 22.540 | +26.660 | +0.355115 |
| Gap infill | 99.5078 | 16.880 | −4.152 | −0.167488 |
| Inner wall | 99.7227 | 37.189 | −1.428 | −0.045430 |
| Internal solid infill | 99.6501 | 21.951 | +7.583 | +0.158296 |
| Outer wall | 99.5719 | 58.678 | −6.866 | −0.210357 |
| Overhang wall | 96.8327 | 3.178 | +5.700 | +0.189248 |
| Sparse infill | 99.8014 | 14.918 | −19.247 | −0.638168 |
| Top surface | 99.9349 | 1.401 | +0.401 | +0.014964 |

Absolute errors by layer and feature total 111.491 mm of extruding
path and 3.933091 mm of filament. Our default **Shorter** policy
travels 27,623.912 mm and retracts 2,156 times. The independent
readers found identical deposits across both routing policies.
Each listing has 136,428 deposit moves, no detached or cantilever
layers and 1,533 bridge moves with zero missed contacts. Studio
uses 50,119 deposit moves and represents curves differently.

#### What changed on Benchy

* **Walls.** Of 1,425 loops, 1,340 reached the fitter with their
  original 10 nm coordinates. The remaining loops use the existing
  object-grid path or bypass fitting. The [independent chord
  check](../crates/profiles/examples/compare_x1c/curves.rs) measured
  7,039 printable curve intervals and a maximum deviation of 11.996 µm
  on those intervals, within the 12 µm limit. Inner and outer wall
  differences fell by 1.417 and 1.796 mm² respectively.
* **Sparse infill.** We still select 877 turns. The fit stage now
  splits four at the same port opening. The wall change alone
  increased the sparse difference from 6.525 to 15.320 mm². Fitting
  sparse paths on their original coordinates reduced it to 14.918 mm².
  The four [clearance failures](x1c-validation.md#four-returns-at-a-port)
  explain 19.460 mm of lost path after extending the free ends. This
  outweighs the footprint improvement on the walls.
* **Travel.** On layer 38 the order of two groups of floating
  shell strokes changed. The error went from −50.319 to +1.581 mm.
  On layer 26 it went from +24.615 to −4.545 mm and on layer 69
  from −22.352 to +1.050 mm. The sum of absolute layer errors fell
  by 105.922 mm, while the signed difference grew by 62.279 mm.
  On layer 30 alone the sparse split changed the travel error from
  −4.412 to +18.575 mm.
* **Bridges.** The guide changes left this listing byte-identical
  to the build with just the two fitter changes and the floating
  order correction. The largest remaining footprint discrepancy is
  still layer 20. The [seven unsupported bridge turns](#remaining-bridge-contact-difference)
  remain deliberately absent.

The largest remaining travel errors are +64.040 mm on layer 2,
−42.138 mm on layer 73, −32.036 mm on layer 3 and −28.276 mm on
layer 75. After editing the shutdown template, all 240 layers of
wall fitting, sparse walks, fitted sparse paths, bridge areas,
narrow strokes and path ordering were reused. Only one of 1,287
G-code parses ran again.

### Sparse turns and narrow loop order

The following sections record earlier builds against the same reference.

We [replayed the Studio operations](x1c-validation.md#sparse-turns-and-narrow-loop-starts)
on synthetic and captured inputs, then [compared 65 other parts](x1c-validation.md#results-on-65-parts).
The table uses **Studio routing** and the pinned Studio listing.
Distances are in millimetres. Positive errors mean our total is
larger. The last column sums the magnitudes of the differences on
all 240 physical layers, assigning travel to its destination layer.

| Model body | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path | 119,061.108 | 119,052.251 | +8.857 | 73.633 |
| Filament | 3,860.555600 | 3,861.360010 | −0.804410 | 2.598326 |
| Travel | 28,743.088 | 28,730.056 | +13.033 | 940.340 |
| Retraction pairs | 2,213 | 2,199 | +14 | 56 |

The footprint intersection over union is **99.858557%**. The
**67.651 mm²** of disagreement includes 33.189 mm² only here and
34.463 mm² only in Studio. Another 0.900 mm² of shared material differs
in feature assignment. Each row compares the footprint of just that
feature. Their areas can overlap, so adding the rows would double-count
some discrepancies.

| Feature | Intersection over union, % | Difference, mm² | Path error, mm | Filament error, mm |
| --- | ---: | ---: | ---: | ---: |
| Bottom surface | 99.0647 | 1.804 | −1.519 | −0.059064 |
| Bridge | 99.2975 | 13.762 | −17.609 | −1.043099 |
| Floating vertical shell | 98.9308 | 22.540 | +26.660 | +0.355115 |
| Gap infill | 99.5078 | 16.880 | −4.152 | −0.167503 |
| Inner wall | 99.7121 | 38.606 | −1.449 | −0.046155 |
| Internal solid infill | 99.6432 | 22.385 | +7.666 | +0.160886 |
| Outer wall | 99.5588 | 60.474 | −7.058 | −0.216324 |
| Overhang wall | 96.8328 | 3.178 | +5.701 | +0.189298 |
| Sparse infill | 99.9131 | 6.525 | +0.216 | +0.007474 |
| Top surface | 99.9349 | 1.401 | +0.401 | +0.014962 |

Absolute errors by layer and feature total 92.517 mm of extruding
path and 3.303296 mm of filament. Our default **Shorter** policy
travels 27,634.513 mm and retracts 2,159 times. Independent readers
found identical deposits across the two routing policies. Each
listing has 136,801 deposit moves, no detached or cantilever layers
and 1,533 bridge moves with zero missed contacts. Studio represents
curves differently and uses 50,119 deposit moves. The paths differ
even where their regions almost coincide.

After editing the shutdown template, all 240 layers of sparse
contours, sparse walks, fitted sparse paths, bridge candidates,
bridge areas, narrow strokes and path ordering were reused. Only
one of 1,286 G-code parses ran again.

#### Previous path differences

The largest travel errors are +64.040 mm on layer 2, −50.319 mm on
layer 38, −42.138 mm on layer 73, −32.036 mm on layer 3 and
−28.276 mm on layer 75. In aggregate, absolute layer travel
error fell by 65.568 mm. Total path length moved 0.336 mm further
from Studio even though the sum of absolute layer errors fell by
0.430 mm.

* **Sparse infill.** Keeping the original shell cut, the surviving
  pockets and the mesh-relative grid through the boundary walk
  reduced the feature difference from 17.260 to 6.525 mm². On
  layers 36 and 182 the rows now connect to the same neighbours,
  and on layer 54 a stroke now takes both detours. Across those
  three layers the difference fell from 10.150 to 0.051 mm².
  Layer 26 got worse by 0.215 mm². On layer 33, which still
  accounts for 1.221 mm², Studio replaces a short return with a
  chord. Dropping its tip seems to move it only 33 µm, but at
  equal fractions of the two paths the displacement reaches
  45.277 µm. We retain the [40 µm limit](../crates/slicer/src/classic/arcs.rs).
* **Loop openings.** On layer 75 the second island now opens two
  contours within 1 µm of Studio, near Y = 121.625 mm. The
  travel error fell from −40.525 to −28.276 mm. On layer 199
  the outer opening moved from Y = 134.761 to 117.240 mm and
  the travel error went from +20.609 to −0.424 mm. The innermost
  loop on layer 195 still needs investigation.
* **A routing regression.** On layer 92 the bow opening moved from
  Y = 128.742 to 122.061 mm. Studio opens at 122.479 mm. Moving
  closer crossed a routing decision between 122.156 and 122.157 mm.
  The tagged C++ sorter reproduced the change in order of the six
  paths for all 720 permutations of the input. We now retract once
  less than Studio and the travel error went from −1.124 to
  −15.190 mm. Adjusting the sorter would hide an upstream difference.
* **Supported material.** The [seven unsupported bridge turns](#remaining-bridge-contact-difference)
  and the [floating shell span check](../crates/slicer/src/solid/concentric.rs)
  account for differences we deliberately retain. The largest
  overall footprint difference is on layer 20, at 7.397 mm².
  The bridge difference on that layer alone is 7.249 mm².

### Bridge candidates, direction guides and solid openings

The [source controls](x1c-validation.md#bridge-candidates-and-direction-guides)
cover the internal bridge threshold, guide intersections, straight
segments and loop openings. The [short-edge rule](x1c-validation.md#short-solid-segments)
was evaluated on 50 parts. The [55-part follow-up](x1c-validation.md#results-on-55-parts)
corrected the start of the vote around holes and left both Benchy
listings byte-identical. This comparison uses the unmodified pinned
Studio listing. All distances are in millimetres. Positive errors mean
our listing contains more. Travel and pairs use **Studio routing**.

| Model body | Our listing | Studio | Difference | Sum of absolute layer errors |
| --- | ---: | ---: | ---: | ---: |
| Extruding path | 119,060.772 | 119,052.251 | +8.521 | 74.063 |
| Filament | 3,860.541423 | 3,861.360010 | −0.818587 | 2.613505 |
| Travel | 28,746.676 | 28,730.056 | +16.621 | 1,005.908 |
| Retraction pairs | 2,218 | 2,199 | +19 | 57 |

Across 240 physical layers the intersection over union is **99.843689%**.
Of the **74.767 mm²** of disagreement, 35.832 mm² occurs only here and
38.935 mm² only in Studio. Another 0.897 mm² of shared material differs
in feature assignment. Each row below compares the footprint of just
that feature. These areas overlap. Adding the rows would double-count
some discrepancies.

| Feature | Intersection over union, % | Difference, mm² | Path error, mm | Filament error, mm |
| --- | ---: | ---: | ---: | ---: |
| Bottom surface | 99.0647 | 1.804 | −1.519 | −0.059064 |
| Bridge | 99.2965 | 13.782 | −17.602 | −1.042717 |
| Floating vertical shell | 98.9301 | 22.555 | +26.667 | +0.355383 |
| Gap infill | 99.5078 | 16.880 | −4.152 | −0.167483 |
| Inner wall | 99.7121 | 38.606 | −1.449 | −0.046138 |
| Internal solid infill | 99.6381 | 22.706 | +7.957 | +0.167300 |
| Outer wall | 99.5588 | 60.474 | −7.058 | −0.216349 |
| Overhang wall | 96.8328 | 3.178 | +5.701 | +0.189302 |
| Sparse infill | 99.7704 | 17.260 | −0.424 | −0.013781 |
| Top surface | 99.9349 | 1.401 | +0.401 | +0.014960 |

The sum of absolute errors by layer and feature is 93.256 mm of
extrusion and 3.325 mm of filament. Bridge differences include the
[seven unsupported turns](#remaining-bridge-contact-difference).
We kept the contact check. Both of our listings have 136,788 deposits
and 1,531 bridge moves with zero missed contacts. Neither listing
has a detached or cantilever layer. The default **Shorter** policy
has 27,684.023 mm travel and 2,160 pairs with the same deposits.

After [fitted extrusion](#fitted-extrusion), nearly straight junctions
and the mesh centre changed the start points offered to routing.
In the isolated mesh centre test, 18 of 20 affected ordinary loops
opened closer to Studio. On layer 2, running Studio's ordering
code on our grouped loops reproduces our order. Ordering the last
nine separately reproduces Studio's order for that group. The Studio
listing prints bridges between the two groups. This points to an
earlier surface or grouping difference. The general
[solid loop controls](x1c-validation.md#solid-loop-openings)
explain why the start and simplification changes remain in place.

Adding the short-edge rule then reduced the overall footprint
difference from 82.073 to 74.767 mm² and absolute layer travel
error from 1,022.255 to 1,005.908 mm. The path error rose from
+5.500 to +8.521 mm. The signed filament error grew from −0.751788
to −0.818587 mm while absolute layer error fell from 2.869828 to
2.613505 mm. The two innermost loop starts at layers 198 and 199
now lie 0.001 and 0 mm from their Studio counterparts, down from
0.145 and 0.183 mm. The innermost on layer 195 still opens on the
opposite side, 11.907 mm away. Other loops also got worse. On layer
130 one previously near-matching opening moved 5.936 mm away.

A shutdown-template edit reused all 240 layers of bridge candidates,
bridge areas, narrow strokes, shell seams and path ordering, and the
flow check. Only one of 1,286 G-code parses ran again.

#### Earlier loop openings and sparse connections

The largest travel errors were +64.201 mm on layer 2, −50.319 mm on
layer 38, −42.141 mm on layer 73 and −40.525 mm on layer 75. Two
of these layers show how geometry changes the sequence presented
to the router.

* **Layer 73.** From the first differing shell through the next island
  entry, we travel 68.260 mm and Studio travels 110.344 mm. The
  [span check](../crates/slicer/src/solid/concentric.rs) chooses
  transverse rows where Studio has a lead, five loops and a centre
  line. At Y = 126 mm one Studio move runs 0.2945 mm from a lower
  sparse strand. The nominal beads overlap, but the centre misses
  the supporting bead by 0.0695 mm.
* **Layer 75.** The analogous group accounts for −28.287 mm. At
  Y = 126 mm the two beads have a 0.2475 mm edge gap. Studio's
  19.660 mm unsupported line exceeds the 14 mm export limit. On
  the second island another −12.246 mm comes from three loops. The
  tagged path sorter visits them in our order given our openings,
  and in Studio's order given Studio's openings. One candidate
  near Y = 121.625 mm exists in the unsimplified chain. Of 42
  cyclic starts in both directions, only protecting that point as
  the first junction keeps it as the opening. The initial traversal
  of the skeleton remains to be verified.

Four layers account for 11.376 mm² of the 17.260 mm² sparse infill
disagreement. On layers 182 and 36 the same rows connect to opposite
neighbours. On layer 54 a straight row in our output takes two
detours in Studio. On layer 33 Studio fits a single chord across a
short return. Each pair has the same number of sparse chains. Of
875 selected turns, none failed the clearance check. These findings
separate the choice of turn and curve fitting from a global shift
of the sparse grid.

### Fitted extrusion

At this checkpoint both routing policies consumed **3,860.602670 mm** of filament
against **3,861.360010 mm** in the pinned Studio model body. This
change carries the pitch used to place the rows through to the
[extrusion calculation](../crates/slicer/src/fitted.rs).
The [cross-model controls](x1c-validation.md#fitted-extrusion)
cover widths on both sides of a rounding threshold.

| Filament error in mm, Studio routing | Before | Fitted pitch |
| --- | ---: | ---: |
| Signed total | −0.731051 | −0.757340 |
| Sum of absolute layer errors | 3.050789 | 2.877258 |
| Sum of absolute layer and feature errors | 3.839229 | 3.638650 |

The change reduces the opposing solid infill errors on layers 41 and
42. Over the whole model the solid infill difference went from +0.235
to +0.222 mm, the bottom difference from −0.045 to −0.059 mm and
the bridge difference from −1.042 to −1.041 mm. More cancellation in
the previous file made its total look closer.

All 240 layers retain the [previous paths and footprints](#top-contour-order-and-classic-bead-widths).
The intersection over union is 99.8285% with 82.041 mm² of disagreement.
The residuals with Studio routing are +5.724 mm of extruding path,
+9.848 mm travel and +22 retraction pairs. The sum of absolute layer
travel errors remains 957.613 mm. The **−17.616 mm** bridge path
difference reflects geometry, including the [contact guard](#remaining-bridge-contact-difference).

### Automatic bridge direction

Changing the orientation of clipped guides, the nearest-guide search,
sampling and the angle vote left both 240-layer Benchy listings
byte-identical to the [measurements below](#top-contour-order-and-classic-bead-widths).
The independent readers again found 134,905 deposits with the same
positions under both routing policies. All 1,530 bridge moves passed
the contact check. Editing the shutdown procedure reused all 240
bridge area and ordering results and re-parsed one of 1,283 blocks.

The [45-part comparison](x1c-validation.md#results-on-45-parts) shows
where these operations do affect the printed paths. It includes a new
contact failure on the holder. A match on Benchy alone would miss it.

### Top contour order and Classic bead widths

This comparison keeps the same 240 physical layers and pinned listing.
The [controls on other parts](x1c-validation.md#top-contours-and-classic-bead-widths)
separate the contour, search and bead calculations.

| Model body | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: |
| Extruding path, mm | 119,057.974 | 119,057.974 | 119,052.251 |
| Filament, mm | 3,860.629 | 3,860.629 | 3,861.360 |
| Travel, mm | 27,586.768 | 28,739.904 | 28,730.056 |
| Retraction pairs | 2,161 | 2,221 | 2,199 |
| Sum of absolute layer travel errors, mm | 4,120.886 | 957.613 | 0 |
| Sum of absolute layer retraction errors | 278 | 58 | 0 |

The signed Studio routing difference fell from +21.824 to **+9.848 mm**.
It hides 957.613 mm of absolute layer differences. Retraction pairs
increased from 21 to 22 above Studio. The signed extruding path difference
is +5.724 mm. Absolute extruding path errors sum to 74.122 mm by layer
and 92.799 mm by layer and feature. The corresponding filament numbers
are −0.731, 3.051 and 3.839 mm.

Footprint disagreement increased by 0.011 mm² to **82.041 mm²** at
**99.8285%** intersection over union. We cover 39.641 mm² that Studio
does not, and Studio covers 42.400 mm² that we do not. Another 0.919 mm²
is covered by both with different feature labels. Feature footprints
can overlap. The signed columns below are ours minus Studio.

| Feature | Footprint IoU | Difference, mm² | Extruding path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: | ---: |
| Outer wall | 99.559% | 60.474 | −7.058 | −0.216 |
| Inner wall | 99.712% | 38.606 | −1.449 | −0.046 |
| Overhang wall | 96.833% | 3.178 | +5.701 | +0.189 |
| Gap infill | 99.508% | 16.880 | −4.152 | −0.168 |
| Internal solid infill | 99.444% | 34.892 | +5.844 | +0.235 |
| Floating vertical shell | 98.469% | 32.341 | +25.998 | +0.360 |
| Sparse infill | 99.771% | 17.234 | −0.426 | −0.014 |
| Top surface | 99.935% | 1.401 | +0.401 | +0.015 |
| Bottom surface | 99.065% | 1.804 | −1.519 | −0.045 |
| Bridge | 99.295% | 13.818 | −17.616 | −1.042 |

Each row below adds one change to the preceding build. The separate
search cost and pinched-row changes each left the preceding Benchy
listing byte-identical.

| Studio routing | Gap difference, mm² | All features, mm² | Signed travel Δ, mm | Absolute layer travel error, mm |
| --- | ---: | ---: | ---: | ---: |
| Previous | 17.008 | 82.030 | +21.824 | 1,007.526 |
| Group and order gaps on the working grid | 17.000 | 82.049 | +11.216 | 956.262 |
| Order top rows by inner contours | 17.019 | 82.049 | +9.860 | 957.617 |
| Round bead width once | 16.880 | 82.041 | +9.848 | 957.613 |

On layers 70–73 the first change moved nine visible gap vertices by
1 µm. Four now agree exactly, two are closer and three moved farther
from Studio. The new coverage changed the interior and then the floating
shell on layer 73. Its length went from 269.511 to 269.311 mm against
265.936 mm in Studio. Of 184 comparable pairs of gap arms sharing
a start, 16 still ran in the opposite order, down from 25.

Rounding after the height correction preserved XY on all 19,666 gap
segments. It narrowed 1,160 of them by 1 µm over 658.048 mm. The filament
change from these segments was −0.053623 mm. Four sparse and 39 solid
segments accounted for the balance of the −0.053556 mm change in
the listing. Our deposition stage still uses the rounded width.
Using Studio's floating-point flow on those same perimeter gap paths
would add 0.011612 mm in an isolated calculation.

Both saved files matched their plans and contained the same 134,905
deposits. All 1,530 bridge moves passed the landing reader. The
[contact and span guards](#narrow-contours-visibility-rays-and-bridge-collisions)
remain active. A shutdown template edit reused all 240 layers of gap
geometry, top rows, spacing links and path order. Only one of 1,283
listing chunks needed fresh parsing and replay.

### Top spacing and Classic gap paths

The [source controls and cross-model results](x1c-validation.md#top-spacing-and-gap-order)
cover the initial Studio top sweep, the remaining top pockets and the
individual width runs of Classic gap paths. Both routing policies use
the same geometry. The reference listing, process settings and physical
layer numbers are unchanged.

| Model body | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: |
| Extruding path, mm | 119,057.922 | 119,057.922 | 119,052.251 |
| Filament, mm | 3,860.686 | 3,860.686 | 3,861.360 |
| Travel, mm | 27,586.928 | 28,751.880 | 28,730.056 |
| Retraction pairs | 2,161 | 2,220 | 2,199 |
| Sum of absolute layer travel errors, mm | 4,120.730 | 1,007.526 | 0 |
| Sum of absolute layer retraction errors | 278 | 57 | 0 |

Footprint disagreement fell from 82.508 to **82.030 mm²**. We have
39.667 mm² of unique coverage and Studio has 42.363 mm². The intersection
over union is **99.8285%**. Another 0.920 mm² is covered by both with
different roles. Differences below are ours minus Studio. Feature
footprints can overlap, so their differences do not add to the total.

| Feature | Footprint IoU | Difference, mm² | Extruding path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: | ---: |
| Outer wall | 99.559% | 60.474 | −7.058 | −0.216 |
| Inner wall | 99.712% | 38.606 | −1.449 | −0.046 |
| Overhang wall | 96.833% | 3.178 | +5.701 | +0.189 |
| Gap infill | 99.504% | 17.008 | −4.327 | −0.115 |
| Internal solid infill | 99.444% | 34.887 | +5.769 | +0.234 |
| Floating vertical shell | 98.469% | 32.331 | +26.198 | +0.366 |
| Sparse infill | 99.771% | 17.233 | −0.429 | −0.014 |
| Top surface | 99.935% | 1.401 | +0.401 | +0.015 |
| Bottom surface | 99.065% | 1.804 | −1.519 | −0.045 |
| Bridge | 99.295% | 13.818 | −17.616 | −1.042 |

With Studio routing, the signed travel difference changed from
−62.889 to +21.824 mm and retractions from +12 to +21. The sum of
absolute extruding path errors fell from 86.465 to 74.395 mm by layer
and from 105.522 to 93.198 mm by layer and feature. The equivalent
filament errors are 3.042 and 3.846 mm. The signed filament difference
grew from −0.659 to −0.674 mm.

The following comparisons isolate the operations in order. The first
row uses the previous build. The second keeps the new Classic width
boundaries, branch reconnection and routing fixes. The third retains
the working grid through top gap tracing. The fourth also accounts for
Studio's temporary zero-flow links before inserting gaps.

| Cumulative change | Gap footprint difference, mm² | Gap path Δ, mm | Layer 43 gap difference, mm² | Layer 78 gap difference, mm² |
| --- | ---: | ---: | ---: | ---: |
| Previous | 20.061 | +3.074 | 0.799 | 0.372 |
| Classic gaps | 20.022 | +3.073 | 0.799 | 0.372 |
| Top tracing | 18.752 | +6.324 | 0.788 | 0.400 |
| Top spacing | 17.008 | −4.327 | 0.242 | 0.536 |

On layer 43 the listing contains two 1.061 mm moves with no extrusion
between halves of a row. The spacing mask removed the five predicted
extra gap paths while keeping all 100 deposited rows. On layer 78 the
gap path difference dropped from +1.570 to +0.282 mm while footprint
agreement worsened. One first-row endpoint is at Y132.639 instead of
Y132.597 mm. The shorter first turn changes sides, so different pockets
survive the spacing subtraction. Clipping is already different before
the sweep. Adjusting the search tie rule would hide that discrepancy.

Both saved files matched their plans and contained the same 134,901
deposits. All 1,530 bridge moves passed the landing reader. The
[existing contact and span limits](#narrow-contours-visibility-rays-and-bridge-collisions)
remain in force. A shutdown template edit reused all 240 layers of
ordering and the travel plan. One of 1,282 listing chunks needed fresh
parsing and replay.

### Narrow contours, visibility rays and bridge collisions

The [intermediate controls and cross-model comparison](x1c-validation.md#preparing-narrow-contours)
use the same 240-layer reference. [Narrow contours](../crates/slicer/src/geometry/fine/outline.rs)
now accumulate the area of successive shortcuts before placing variable
width lines. The visibility search resolves tied hits in Studio's order.
Nearby internal bridges inherit the direction of the first colliding
island before grouping by direction.

| Model body | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: |
| Extruding path, mm | 119,065.323 | 119,065.323 | 119,052.251 |
| Filament, mm | 3,860.701 | 3,860.701 | 3,861.360 |
| Travel, mm | 27,580.753 | 28,667.167 | 28,730.056 |
| Retraction pairs | 2,161 | 2,211 | 2,199 |
| Sum of absolute layer travel errors, mm | 4,120.557 | 1,037.005 | 0 |
| Sum of absolute layer retraction errors | 276 | 58 | 0 |

Nominal footprint disagreement fell from 87.889 to **82.508 mm²**,
with 39.952 mm² unique to us and 42.557 mm² unique to Studio. The
intersection over union is **99.8275%**. Shared coverage with different
roles measured 0.930 mm². The changed fill features were as follows.

| Feature | Footprint IoU | Difference, mm² | Extruding path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: | ---: |
| Floating vertical shell | 98.469% | 32.331 | +26.198 | +0.366 |
| Internal solid infill | 99.444% | 34.887 | +5.769 | +0.234 |

With Studio routing, signed extrusion error grew from +5.084 to
+13.072 mm. The sum of absolute errors fell from 99.417 to 86.465 mm
across layers and from 123.188 to 105.522 mm across layer and feature.
The filament delta was −0.659 mm, with absolute errors of 3.134 and
3.967 mm respectively. The floating shell on layer 46 moved from
+4.909 to −0.149 mm and internal solid on layer 191 from +1.784 to
−0.061 mm. Layer 180 went from −1.323 to +1.777 mm of internal solid
even as its footprint disagreement dropped from 0.739 to 0.552 mm².

The six layers with a [transverse replacement](../crates/slicer/src/solid/concentric.rs)
account for +24.007 mm of the +26.198 mm floating shell difference.
The independent reader sampled each Studio floating-shell move at
intervals of at most 0.04 mm. A centre counts as supported when over
a previous bead. The wider contact test allows any positive overlap
of the two nominal bead widths. Values are maximum gaps in mm.

| Layer | Studio centre | Studio positive overlap | Our positive overlap |
| ---: | ---: | ---: | ---: |
| 73 | 20.405 | 0.000 | 0.040 |
| 75 | 19.660 | 19.660 | 0.396 |
| 77 | 18.439 | 0.000 | 0.000 |
| 79 | 17.115 | 17.115 | 0.374 |
| 83 | 13.624 | 13.624 | 0.389 |
| 87 | 9.221 | 9.221 | 0.371 |

The generator keeps its centre support check and the independent 14 mm
line-span export limit. Layers 75 and 79 exceed that limit even with the
wider contact test in Studio's listing. Bridge disagreement remains
13.818 mm² and −17.616 mm. On layer 20, following a shallow bank to its
far edge would add about 0.87 mm to each of two shortened rows. The
fraction of each end cap supported by the bank would fall from 91.7%
to 50.3%. We kept the existing landing policy.

Both routing policies produced the same 134,921 deposits. All 1,530
bridge moves passed the landing reader. The saved files matched their
plans and all 240 layers of narrow strokes, bridge areas and ordering
were reused after a shutdown template edit, along with the visibility
field.

### Arc selection, sibling order and aligned seams

The [source and threshold checks](x1c-validation.md#arc-selection-before-clearance)
changed which arcs survive the greedy fit. The subsequent
[routing change](x1c-validation.md#ordering-sibling-perimeters) changed
five other parts. We also [checked aligned seams](x1c-validation.md#aligned-seam-controls)
and [matched the visibility mesh transform](x1c-validation.md#coordinates-of-the-visibility-mesh).
Both Benchy listings remained byte-identical across the routing and seam
changes. All values below use the same pinned Studio listing and 240
physical layers.

| Model body | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: |
| Extruding path, mm | 119,057.335 | 119,057.335 | 119,052.251 |
| Filament, mm | 3,860.482 | 3,860.482 | 3,861.360 |
| Travel, mm | 27,599.202 | 28,668.702 | 28,730.056 |
| Retraction pairs | 2,164 | 2,213 | 2,199 |
| Sum of absolute layer travel errors, mm | 4,147.204 | 1,058.872 | 0 |
| Sum of absolute layer retraction errors | 277 | 64 | 0 |

Nominal footprint disagreement fell from 88.328 to **87.889 mm²**.
Of that, 43.251 mm² occurs only here and 44.638 mm² only in Studio.
The intersection over union is **99.8163%**. Another 0.951 mm² has
shared coverage assigned to different features. Per-feature differences
can overlap, so they do not sum to the overall disagreement.

| Feature | Footprint IoU | Difference, mm² | Extruding path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: | ---: |
| Outer wall | 99.559% | 60.474 | −7.058 | −0.216 |
| Inner wall | 99.712% | 38.606 | −1.449 | −0.046 |
| Overhang wall | 96.833% | 3.178 | +5.701 | +0.189 |
| Gap infill | 99.415% | 20.061 | +3.074 | −0.101 |
| Bridge | 99.295% | 13.818 | −17.616 | −1.042 |
| Floating vertical shell | 98.261% | 36.758 | +27.641 | +0.301 |
| Internal solid infill | 99.289% | 44.701 | −3.662 | +0.080 |
| Sparse infill | 99.771% | 17.233 | −0.429 | −0.014 |
| Bottom surface | 99.065% | 1.804 | −1.519 | −0.045 |
| Top surface | 99.935% | 1.401 | +0.401 | +0.015 |

Studio routing minus Studio gives +5.084 mm of extruding path,
−0.878 mm of filament, −61.354 mm of travel and 14 extra retraction
pairs. Absolute errors sum to 99.417 mm of extruding path and 3.296 mm
of filament across layers, or 123.188 mm and 4.364 mm when split
further by feature.

Independent checks matched both files to their plans, confirmed the
same 134,730 deposits across policies and verified positive contact
on all 1,530 bridge moves. Changing the shutdown template reused all
240 layers of sparse walks, fitting, bridge areas and ordering, plus
239 provisional walks.

### Cross-model validation and midpoint rounding

The [development and held-out comparisons](x1c-validation.md) found a
flat roof one layer too low on a real part. [Studio's layer construction](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObjectSlice.cpp#L37-L54)
computes the midpoint before casting to a mesh plane. Our integer
heights now follow that order. Bridge contact uses exact point-to-track
distance comparisons, including a reversed diagonal bank at tangency.
Shell opening scores read the previous layer's contour walk, while
long-span and bridge contact checks use the fitted paths. The original
Studio listing and all 240 Benchy layer heights remain unchanged.

| Model body | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: |
| Extruding path, mm | 119,057.31 | 119,057.31 | 119,052.25 |
| Filament, mm | 3,860.48 | 3,860.48 | 3,861.36 |
| Travel, mm | 27,599.14 | 28,668.63 | 28,730.06 |
| Retraction pairs | 2,164 | 2,213 | 2,199 |
| Sum of absolute layer travel errors, mm | 4,147.23 | 1,058.93 | 0 |
| Sum of absolute layer retraction errors | 277 | 64 | 0 |

Footprint disagreement rose from [88.168](#fitted-sparse-paths-pointed-shells-and-bridge-headings)
to **88.328 mm²**, including 43.427 mm² unique to us and 44.901 mm²
unique to Studio. IoU was **99.8154%**. Shared material with different
features measured 0.951 mm². The changes stay because the intermediate
operations now match the source more closely and resolve a missing
bridge landing on the development holder. Moving clearance after sparse
path fitting subsequently [recovered turns on four other parts](x1c-validation.md#clearance-after-fitting).
All 875 Benchy returns passed both versions of the guard. Both Benchy
listings remained byte-identical to this run.

| Feature | Footprint IoU | Extruding path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: |
| Outer wall | 99.553% | −7.079 | −0.217 |
| Inner wall | 99.712% | −1.451 | −0.046 |
| Overhang wall | 96.832% | +5.701 | +0.189 |
| Gap infill | 99.415% | +3.074 | −0.101 |
| Bridge | 99.295% | −17.616 | −1.042 |
| Floating vertical shell | 98.261% | +27.641 | +0.301 |
| Internal solid infill | 99.289% | −3.662 | +0.080 |
| Sparse infill | 99.771% | −0.429 | −0.014 |
| Bottom surface | 99.065% | −1.519 | −0.045 |
| Top surface | 99.935% | +0.401 | +0.015 |

Signed differences above use Studio routing minus Studio. The absolute
differences summed across physical layers were 99.442 mm of extruding
path and 3.296 mm of filament. Summing by layer and feature gave
123.231 and 4.364 mm respectively. Total travel was 61.426 mm shorter,
with 14 extra retraction pairs. The independent readers matched the
saved files to the plans and confirmed identical deposits across both
routes. All 1,530 bridge moves passed contact. A shutdown template edit
reused all 240 layers of contour walks, fitting, bridge areas, narrow
strokes and order. The physical printer was not involved.

### Fitted sparse paths, pointed shells and bridge headings

Both policies used the [same reference](#3dbenchy-on-the-x1-carbon).
Previous refers to [the preceding Studio routing result](#fitted-classic-walls-and-monotonic-regions).
Shorter travel is the default. The other column uses
`SLICER_COMPARE_STUDIO_ROUTING=1`. All distances cover the model body.

| Model body | Previous | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,048.26 | 119,057.56 | 119,057.56 | 119,052.25 |
| Filament, mm | 3,860.22 | 3,860.49 | 3,860.49 | 3,861.36 |
| Travel, mm | 28,604.05 | 27,599.49 | 28,655.77 | 28,730.06 |
| Retraction pairs | 2,212 | 2,164 | 2,213 | 2,199 |
| Sum of absolute layer travel errors, mm | 1,089.56 | 4,146.96 | 1,067.47 | 0 |
| Sum of absolute layer retraction errors | 67 | 277 | 64 | 0 |

The nominal deposited footprint IoU was **99.816%**. Area unique to
one listing fell from 100.66 to **88.17 mm²**, comprising 43.33 mm²
on our side and 44.84 mm² on Studio's. Shared material classified
differently fell from 1.029 to 0.952 mm². Features can overlap.
The signed differences use our Studio routing run minus Bambu Studio.

| Feature | Footprint IoU | Extruding path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: |
| Outer wall | 99.554% | −7.09 | −0.217 |
| Inner wall | 99.710% | −1.45 | −0.046 |
| Overhang wall | 96.832% | +5.70 | +0.189 |
| Gap infill | 99.416% | +3.37 | −0.101 |
| Bridge | 99.304% | −17.63 | −1.035 |
| Floating vertical shell | 98.262% | +27.64 | +0.301 |
| Internal solid infill | 99.288% | −3.68 | +0.078 |
| Sparse infill | 99.768% | −0.42 | −0.014 |
| Bottom surface | 99.065% | −1.52 | −0.045 |
| Top surface | 99.935% | +0.39 | +0.015 |

The net differences were +5.308 mm of deposition and −0.875 mm of
filament. Summing magnitudes on each physical layer gave 99.215 and
3.292 mm. Summing by layer and feature gave **123.045 and 4.362 mm**.
Travel was 74.284 mm shorter, with 14 more retractions. Layer 38
accounts for −50.29 mm. Its last two direct transfers into floating
shells are 15.81 and 10.44 mm here, against 41.06 and 19.55 mm after
sparse infill in Studio. Layer 2 increased from +20.83 to +34.32 mm,
while layer 187 changed from −28.56 to +6.91 mm.

* [Sparse path fitting](../crates/slicer/src/connect/fit.rs) uses the
  [40 µm tolerance from Studio](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/LayerRegion.cpp#L1085-L1101).
  Of 210 chains, 118 changed, preserving the free ends, widths and
  turn counts. Sparse disagreement fell from 35.50 to 17.47 mm².
  The output still uses linear moves. Sparse moves rose from 4,507 to
  5,824 against 2,449 in Studio including 497 arcs. Moves under
  0.1 mm fell from 554 to 83 against 32 in Studio.
* [Narrow strokes](../crates/slicer/src/solid/bands/skeleton.rs) retain
  central edges that begin on shallow pointed boundaries, following
  [Studio's default](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Arachne/SkeletalTrapezoidation.hpp#L135).
  The floating-shell shortfall on layer 38 fell from 11.18 to 0.90 mm.
  The transverse fallback on long unsupported strands remains active.
* [Bridge direction](../crates/slicer/src/bridge/candidates/air.rs)
  recovers an edge split lost in projection only with evidence from
  both contours. This affects the direction vote. Physical landing
  checks still use the deposited tracks. Two layer 160 headings moved
  from about 177° to 77.95° and 84.49°, compared with 77.93° and 84.54°.
  Bridge disagreement on that layer fell from 1.162 to 0.287 mm².
* [Studio routing](../crates/slicer/src/planning/studio/fills.rs)
  retains a common surface for split solid strokes within the same
  island. The default order has no new dependency on those groups.

Layer 20 retains twelve bridge rows. Shortening two rows costs 15.781 mm,
the other row differences recover 2.213 mm and five missing turns cost
another 2.585 mm. Three of Studio's interior corners lack positive
overlap with earlier material by 9.6, 295.6 and 122.6 µm. Copying that
path would violate the current [landing check](../crates/slicer/src/validation/landings.rs).

The independent readers confirmed the same 134,526 deposits across
the two policies. All 1,531 bridge moves passed contact, and the island,
span and retraction checks passed. The two-ring test passed on 20 layers.
A shutdown edit reused sparse walks, fitted paths, bridge areas, narrow
strokes and ordering on all 240 layers. These are offline checks.

### Fitted Classic walls and monotonic regions

The matched [240-layer listing](#3dbenchy-on-the-x1-carbon) is unchanged.
The previous column uses [the previous Studio routing run](#wall-support-projected-shells-and-fitted-bridge-flow).
Shorter travel remains the default. The Studio routing column uses
`SLICER_COMPARE_STUDIO_ROUTING=1`. All lengths exclude startup and shutdown.

| Model body | Previous | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,054.65 | 119,048.26 | 119,048.26 | 119,052.25 |
| Filament, mm | 3,860.25 | 3,860.22 | 3,860.22 | 3,861.36 |
| Travel, mm | 28,673.48 | 27,590.79 | 28,604.05 | 28,730.06 |
| Retraction pairs | 2,213 | 2,162 | 2,212 | 2,199 |
| Sum of absolute layer travel errors, mm | 1,120.11 | 4,137.07 | 1,089.56 | 0 |
| Sum of absolute layer retraction errors | 72 | 277 | 67 | 0 |

The nominal deposited footprint IoU rose from 99.708% to **99.790%**.
The area present in only one listing fell from 139.74 to **100.66 mm²**,
with 44.35 mm² unique to our paths and 56.31 mm² unique to Studio.
Shared material assigned different features fell from 7.39 to **1.03 mm²**.
Feature footprints can overlap. The differences below use our Studio
routing run minus Bambu Studio.

| Feature | Footprint IoU | Extruding path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: |
| Outer wall | 99.554% | −7.09 | −0.217 |
| Inner wall | 99.710% | −1.45 | −0.046 |
| Overhang wall | 96.832% | +5.70 | +0.189 |
| Gap infill | 99.416% | +3.37 | −0.101 |
| Bridge | 99.236% | −16.77 | −1.022 |
| Floating vertical shell | 98.077% | +17.36 | +0.016 |
| Internal solid infill | 99.283% | −4.62 | +0.052 |
| Sparse infill | 99.528% | +0.64 | +0.021 |
| Bottom surface | 99.065% | −1.52 | −0.045 |
| Top surface | 99.935% | +0.39 | +0.015 |

The net path difference grew from +2.397 to −3.988 mm and the filament
difference from −1.111 to −1.138 mm. Counting the magnitudes separately
on each layer gives **111.198 mm** of path and **3.616 mm** of filament.
Counting by layer and feature gives **135.664 mm** and **4.705 mm**,
down from 170.126 and 5.773. The [comparison reader](../crates/profiles/examples/compare_x1c/geometry.rs)
reports both under `geometry.sum_absolute_errors`. Most of the net
filament shortfall comes from bridges. The [contact difference](#remaining-bridge-contact-difference)
on layer 20 still accounts for 16.153 mm of missing bridge path and
7.249 mm² of bridge disagreement.

Travel moved farther below Studio (−56.57 to −126.01 mm) even as the
sum of absolute layer errors improved. The largest differences are now
layers 38 (−50.81 mm), 73 (−42.15 mm) and 3 (−33.12 mm). Layer 38
also has 11.18 mm less floating shell. Overhang wall and gap footprints
regressed by 0.31 and 0.12 mm² respectively.

* **Walls.** [Support cuts](../crates/slicer/src/overhang/seams.rs)
  on the raw wall are shared by seam selection and
  [Classic curve fitting](../crates/slicer/src/resolution.rs).
  [Studio's fitter](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ArcFitter.cpp#L97-L148)
  finds arcs before simplifying the remaining straight pieces. Each
  accepted interval retains its endpoints, centre, sweep and source
  indices. Support still requires contact on the actual printable chords.
  The [independent wall check](../crates/profiles/examples/compare_x1c/curves.rs)
  measured 7,035 fitted intervals with a maximum displacement of
  11.996 µm, within the 12 µm limit. Inner and outer footprint
  disagreement fell from 202.16 to 100.06 mm² combined. The cost of
  using straight moves for these curves is **94,003 wall moves** here,
  up from 57,977, versus 30,212 in Studio with native arcs. New chords
  are at least 0.1 mm long before downstream cuts. Wall moves below
  that length fell from 3,048 to 2,511, versus 2,808 in Studio.
* **Shell contact.** The [mesh intersection](../crates/mesh/src/slice.rs)
  uses [Studio's local origin](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Model.cpp#L3527)
  before scaling, then restores the integer displacement. This changed
  the sparse boundary below layer 46. Shared material with different
  roles there fell from 5.969 to 0.007 mm² at the same contact tolerance.
* **Bridges.** [Air bridge ownership](../crates/slicer/src/bridge/candidates/air.rs)
  preserves fine boundaries through growth and clipping. The
  [contested bank pass](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/LayerRegion.cpp#L519-L563)
  subtracts claims across all steps before assigning the remainder.
  [Turn simplification](../crates/slicer/src/bridge/raster.rs) follows
  landing checks. Internal row limits also retain the 10 nm grid.
  Bridge footprint disagreement fell from 21.764 to 14.970 mm². Layer
  2 improved from 4.249 to 1.222 mm² and layer 189 from 3.799 to 0.118 mm².
* **Ordering and continuity.** The [monotonic search](../crates/slicer/src/skin/traversal/ant.rs)
  uses inner crossings, turn costs and [Studio's seeded search](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L3255-L3873).
  In a separate check its orders and orientations matched the C++ routine
  for 2,500 generated region graphs. Above 256 regions the linear-space
  fallback bounds memory. On adjacent bottom and internal solid rows a
  single fitted turn can replace a rejected contour only if all chords
  clear the walls and remain in the fill. Closed perimeter gaps use the
  enclosing exterior wall exit as a shared approximation of Studio's
  [nozzle position](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp#L6576-L6585).
  This keeps deposited geometry independent of the selected route.

#### Independent checks on the fitted paths

Both files contain the same **133,200 deposits** by layer, feature, width
and path. The file-only comparisons reproduced footprint totals, absolute
errors, travel and retractions. The independent scripts found no detached
or cantilever layers, no missed contacts on **1,526 bridge moves**, no
unsupported samples above 10 mm/s and 239 layer changes in both files.
A separate pair of offset hollow parts passed on all 20 layers with
17,690 deposits. The Benchy replay still reports 440 opaque firmware
effects. These are offline checks only.

Editing shutdown reused all 240 layers of support cuts, wall fits,
bridge areas, air turns, bottom turns and path order. Parsing and replay
each recomputed one of 1,276 blocks. On a two-pier beam changing wall
resolution from 6 to 12 µm reused all draft layers, reran one air turn
layer and reused everything on undo. The workspace, comparison example and
cold/warm Benchy run passed 621 test executions. Clippy passed for
all targets with warnings denied.

### Wall support, projected shells and fitted bridge flow

The [reference above](#3dbenchy-on-the-x1-carbon) covers the same 240
physical layers. The previous column is the [earlier Studio routing
run](#wall-projection-bridge-turns-and-variable-width-gaps). Shorter
travel is still the default. The other route uses
`SLICER_COMPARE_STUDIO_ROUTING=1`. All lengths are for the model body.

| Model body | Previous | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,036.09 | 119,054.65 | 119,054.65 | 119,052.25 |
| Filament, mm | 3,859.95 | 3,860.25 | 3,860.25 | 3,861.36 |
| Travel, mm | 28,527.94 | 27,602.05 | 28,673.48 | 28,730.06 |
| Retraction pairs | 2,217 | 2,159 | 2,213 | 2,199 |
| Sum of absolute layer travel errors, mm | 1,549.80 | 4,091.85 | 1,120.11 | 0 |
| Sum of absolute layer retraction errors | 82 | 276 | 72 | 0 |

The nominal deposited footprint IoU rose from 99.681% to **99.708%**.
The area present in only one listing fell from 152.88 to **139.74 mm²**,
with 63.59 mm² unique to our listing and 76.15 mm² unique to Studio.
Shared material assigned different features fell from 13.25 to
**7.39 mm²**. Deltas below use our Studio routing minus Bambu Studio.
Different features can cover the same area.

| Feature | Footprint IoU | Extruding path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: |
| Outer wall | 99.181% | −5.22 | −0.159 |
| Inner wall | 99.333% | −1.62 | −0.052 |
| Overhang wall | 97.125% | +4.16 | +0.138 |
| Gap infill | 99.419% | +4.15 | −0.090 |
| Bridge | 98.891% | −18.48 | −1.101 |
| Floating vertical shell | 97.668% | +2.03 | −0.529 |
| Internal solid infill | 99.152% | +14.36 | +0.557 |
| Sparse infill | 99.524% | +0.90 | +0.030 |
| Bottom surface | 95.817% | +1.73 | +0.080 |
| Top surface | 99.935% | +0.38 | +0.014 |

Cancellation matters here. The overall path difference is +2.397 mm,
but bridges alone are 18.484 mm shorter and solid infill is 14.364 mm
longer. Summing absolute differences over every layer and feature gives
170.126 mm of extrusion and 5.773 mm of filament, previously 225.745 and
7.340 mm. The three largest travel differences are on layers 73
(−42.15 mm), 43 (+41.64 mm) and 3 (−33.17 mm). The largest two almost
cancel. Layer 73 still uses the local transverse fill fallback for long
unsupported strands.

* **Contours and shells.** [Mesh intersections](../crates/mesh/src/slice.rs)
  follow [Studio's scaled interpolation](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/TriangleMeshSlicer.cpp#L257-L285).
  The original section, winding and mesh audit remain available.
  [Top wall limits](../crates/slicer/src/classic/top.rs) and
  [Classic wall offsets](../crates/slicer/src/geometry/fine/offset.rs)
  retain the 10 nm boundary. [Shell projection](../crates/slicer/src/shell.rs)
  now transfers skin cuts onto the precise interior before regularizing
  mixed layers. The shared area with different roles on layers 43 and
  54 dropped to 0.010 and 0.005 mm². Layer 46 regressed to **5.969 mm²**.
  Its bow band is 122 µm from the preceding sparse mask here. Studio
  treats it as floating. Increasing the 0.1 µm contact allowance would
  hide the difference in upstream boundaries.
* **Sparse and bridge paths.** [Sparse contours](../crates/slicer/src/connect.rs)
  caches both insets separately from the contour walk. Full Classic fill
  can reuse the precise outline. An edited sparse mask keeps its cuts.
  Automatic [direction voting](../crates/slicer/src/bridge/expansion/guides.rs)
  recovers unambiguous interior turn vertices on the working grid.
  A short turn on layer 187 changes the fitted row count on layer 188.
  Bridge length there is now within 0.013 mm. When an unsupported turn
  splits a proposed chain, the [sweep](../crates/slicer/src/connect/sweep.rs)
  consumes the chosen link and preserves the next stroke's direction.
  A [separate diameter projection](../crates/slicer/src/fitted.rs)
  follows actual selected chains through placement and scheduling.
  It preserves [the circular section at the fitted spacing](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Flow.cpp#L160-L177)
  for volume and replay. In isolation it reduced absolute layer and
  feature filament error by 0.140 mm, while making the net filament
  shortfall 0.060 mm larger.
* **Seams and order.** [External seam contours](../crates/slicer/src/overhang/seams.rs)
  preserve existing vertices at changes in [support degree](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/OverhangDetector.cpp#L338-L385).
  They use the preceding object layer and remain independent of speeds.
  Mid-edge support splits stay with printable wall bands.
  [Alignment](../crates/slicer/src/seam/align.rs) follows
  [Studio's search reversal](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode/SeamPlacer.cpp#L1413-L1438)
  on populated layers. Slices shows a skipped predecessor. Empty layers
  remain hard stops. Narrow solid routing also preserves the untrimmed
  loop exit and follows the original junction traversal at tied openings.

#### Remaining bridge contact difference

Run the [independent reader](../scripts/check-x1c-islands.py) on each
listing to compare contacts. This diagnostic uses reported line widths
and the actual deposited positions. The supporting set contains all
beads on the previous layer and earlier walls on this layer. Supporting
arcs are tessellated within a nominal 1 µm. Each bridge move contributes
two endpoint tests. A shared corner appears once in the gap list.

```sh
uv run --script scripts/check-x1c-islands.py target/reference/plate_1.gcode --bridge-contacts
```

Studio has seven unsupported interior turns under this rule. They affect
13 of its 1,498 bridge moves. The gaps in micrometres are 9.615, 295.615
and 122.615 on layer 20, 53.746 on layer 39, and 24.785, 53.785 and
432.785 on layer 70. All of Studio's free chain ends land. Our contact
guard splits the unsupported turns. It stayed enabled. Layer 20 alone
has 16.153 mm less bridge extrusion. Reproducing those exact turns
against the same deposited support conflicts with the current check.
This geometric test cannot predict whether a strand will sag in a print.

#### Verification

The default export and the Studio-routing inspection listing have the
same 98,064 deposits by layer, feature, width and path. The file-only
reader reproduced the geometry totals, travel and retractions for each
route. The independent island and retraction scripts found no detached
or cantilever layers, no missed contacts in **2,456 bridge moves** and
239 layer transitions in each listing. The complete model replay still
reports 440 opaque firmware effects. Only offline checks were performed.

Editing the shutdown template reused 240 sparse contour layers, 239
provisional contour layers, 240 seam contour layers and 240 bridge area
layers. Parsing and replay each recomputed one of 1,131 blocks. The
workspace, comparison example and cold/warm Benchy run passed 600 test
executions, including block, hole, multi-object, overhang, stepped shell,
split-turn and cache edit cases. Clippy passed for all targets with warnings
denied. The archive and G-code checks do not certify physical behaviour.

A separate wall diagnostic used the intermediate 140.445 mm² run before
the final inset and seam changes. Of 202.22 mm² combined inner and outer
wall disagreement, 151.54 mm² was closest to a Studio arc. Refitting
finished paths locally with the same width, role, feed and acceleration
boundaries recovered only 6.01 mm². The proximity measurement alone
cannot assign the error to arc output. Inspecting the fit spans **before**
simplification should help isolate the remaining wall differences.

### Wall projection, bridge turns and variable-width gaps

The [same offline X1C project](#directed-sparse-guides) uses aligned
Classic walls, rectilinear infill and 240 physical layers. The previous
column is the [preceding Studio routing result](#wall-contours-supported-turns-and-narrow-solid-paths).
**Shorter travel** is the default. **Studio routing** uses
`SLICER_COMPARE_STUDIO_ROUTING=1`. Both files were reread against
the same 02.09.02.62 listing. All motion here lies between the first
and last model deposits.

| Model body | Previous | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,037.16 | 119,036.09 | 119,036.09 | 119,052.25 |
| Filament, mm | 3,860.01 | 3,859.95 | 3,859.95 | 3,861.36 |
| Travel, mm | 28,890.17 | 27,620.35 | 28,527.94 | 28,730.06 |
| Retraction pairs | 2,210 | 2,147 | 2,217 | 2,199 |
| Sum of absolute layer travel errors, mm | 1,763.90 | 3,985.35 | 1,549.80 | 0 |
| Sum of absolute layer retraction errors | 87 | 280 | 82 | 0 |

[Footprint overlap](#deposited-geometry) increased from 99.676% to
**99.681%**. The area covered by only one listing went from 154.88 to
**152.88 mm²**, with 67.17 mm² only here and 85.72 mm² only in Studio.
The shared area carrying different feature labels fell from 23.13 to
**13.25 mm²**. The following deltas use local Studio routing minus
Bambu Studio. Feature footprints can overlap.

| Feature | Footprint IoU | Extruding path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: |
| Outer wall | 99.134% | −5.41 | −0.165 |
| Inner wall | 99.271% | −1.87 | −0.060 |
| Overhang wall | 97.067% | +3.85 | +0.128 |
| Gap infill | 99.255% | +7.56 | +0.053 |
| Bridge | 98.691% | −18.66 | −1.065 |
| Floating vertical shell | 97.378% | −1.72 | −0.513 |
| Internal solid infill | 99.012% | −1.91 | +0.123 |
| Sparse infill | 99.450% | −0.28 | −0.009 |
| Bottom surface | 95.825% | +1.70 | +0.079 |
| Top surface | 99.915% | +0.57 | +0.020 |

* [Slice closing and shell offsets](../crates/slicer/src/geometry/fine/offset.rs)
  follow [Studio's backtrack filter](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/TriangleMeshSlicer.cpp#L1816-L1874)
  and its Clipper 6.2.9 joins. The Boolean operations still use Clipper2.
  [Wall projection](../crates/slicer/src/shell.rs) keeps the 10 nm
  Classic fill boundary through the common intersection and opening
  where walls alone define the solid. Mixed surfaces use their common
  object grid. This changed layer 34 from 10.03 to 0.003 mm² of shared
  material with different roles. The floating shell on that layer now
  agrees in length to 0.002 mm. Layers 43 and 54 still account for
  7.12 and 2.59 mm² of conflicting roles.
* [Air bridge directions](../crates/slicer/src/bridge/candidates/air.rs)
  use the common body edge when a shared cut between adjacent anchor
  zones rounds into that edge's grid cell. This removed a spurious 28 µm
  exposed segment on layer 2. Expansion, landing and physical contact
  keep the original geometry. [Bridge rows](../crates/slicer/src/bridge/raster.rs)
  follow [Studio's direction priority and first fill group](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L460-L471)
  through the two turn offsets. The 22 long strokes now form 10-row
  and 12-row chains. Their transfer ends 0.001 mm from Studio's.
  Layer 2 bridge disagreement fell from 4.63 to 4.25 mm². The entire
  bridge feature still differs by 25.71 mm². On layer 20 the
  [landing constraint](#sub-top-solids-supported-bridge-ends-and-top-wipes)
  still accounts for 16.35 mm of missing extrusion.
* [Width runs](../crates/slicer/src/bead.rs) restart with the near
  endpoint on an unsplit edge, following [VariableWidth.cpp](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/VariableWidth.cpp#L101-L184).
  [Studio routing](../crates/slicer/src/planning/studio/fills.rs)
  recovers the open gap's original seed order at a shared entry.
  In the isolated routing trial the two arms on layers 79–107 followed
  Studio's order on all 29 layers, up from one. The final gap footprint
  disagreement fell from 27.85 to 25.59 mm².

The sum of absolute extrusion differences by physical layer and feature
fell from 288.0 to 225.7 mm, and the corresponding filament difference
from 9.07 to 7.34 mm. Net differences increased slightly to −16.17 mm
of path and −1.41 mm of filament. Travel moved from +160.12 to −202.12 mm.
Its signed components are −212.30 mm of direct XY, −1.08 mm of wiping,
−40.62 mm of departure shift after wiping, +10.40 mm of vertical motion
and +41.49 mm of other detours. The largest destination-layer differences
are 45 (+48.73 mm), 73 (−42.20 mm) and 48 (−35.86 mm).

A separate overhang trial against the previous geometry attributed about
3.69 mm of extra overhang to the 100 µm minimum split and 0.17 mm to
actual lower-bead contact. Changing those roles allowed a wipe to cross
a contact gap. The existing split, speed and wipe protections were retained.

Both saved files passed the independent island, span and retraction
checks. They contain the same **95,106 deposits**, with all 2,463
planned bridge contacts. No sampled free span exceeded 10 mm/s.
A shutdown edit reused slice closing, vertical shells, bridge candidates,
row fitting and ordering on all 240 layers. A separate prism test
checks that placement and positive density edits reuse Classic fill and
shell projection, changing overlap invalidates them, and undo restores
both. These checks are offline. There are 440 vendor commands with
opaque effects and no physical verification of these files.

### Wall contours, supported turns and narrow solid paths

This comparison uses the [same 240 physical layers](#directed-sparse-guides)
and the [previous Studio routing result](#sub-top-solids-supported-bridge-ends-and-top-wipes).
**Shorter travel** is the default. **Studio routing** uses
`SLICER_COMPARE_STUDIO_ROUTING=1`. The two independent readers measure
the model between the first and last deposits. Layer travel includes the
transfer to the first deposit on that layer.

| Model body | Previous | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,064.65 | 119,037.16 | 119,037.16 | 119,052.25 |
| Filament, mm | 3,860.70 | 3,860.01 | 3,860.01 | 3,861.36 |
| Travel, mm | 28,761.41 | 27,607.69 | 28,890.17 | 28,730.06 |
| Retraction pairs | 2,213 | 2,142 | 2,210 | 2,199 |
| Sum of absolute layer travel errors, mm | 2,036.37 | 3,951.97 | 1,763.90 | 0 |
| Sum of absolute layer retraction errors | 114 | 273 | 87 | 0 |

[Nominal footprint overlap](#deposited-geometry) rose from **99.603% to
99.676%**. The area covered by just one file fell from 190.05 to
**154.88 mm²**, comprising 68.31 mm² only here and 86.57 mm² only in
Studio. A further 23.13 mm² is covered by both with different feature
assignments. Each feature is measured separately and may overlap others.
Signed deltas use local Studio routing minus Bambu Studio.

| Feature | Footprint IoU | Extruding path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: |
| Outer wall | 99.135% | −5.41 | −0.166 |
| Inner wall | 99.272% | −1.71 | −0.055 |
| Overhang wall | 97.065% | +3.87 | +0.128 |
| Gap infill | 99.190% | +5.57 | +0.024 |
| Bridge | 98.642% | −18.93 | −1.074 |
| Floating vertical shell | 96.808% | −31.83 | −1.396 |
| Internal solid infill | 98.816% | +31.48 | +1.103 |
| Sparse infill | 99.446% | −0.26 | −0.008 |
| Bottom surface | 95.824% | +1.57 | +0.074 |
| Top surface | 99.915% | +0.56 | +0.020 |

* [Wall simplification](../crates/slicer/src/resolution.rs) retains separate
  contours for aligned seam selection and for printing. The printable
  contour keeps the original order of vertices, adding detail at the
  ends of [fitted arcs](../crates/slicer/src/classic/arcs.rs).
  Constant-width open gaps also use the curve fit within the selected
  resolution. Depositing moves remain straight segments. Slices exposes
  both contours. Endpoints, winding and topology checks remain in force.
* The [sparse sweep](../crates/slicer/src/connect/sweep.rs) follows
  [Studio's tie order](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L1576-L1582)
  on straight boundaries. Snapping the grid origin before stepping
  improved exact X matches from 266 to 462 of 466 nearby vertical
  scanline positions in the emitted files. The check pairs positions
  within 20 µm on the same layer for strokes over 2 mm. Sparse disagreement
  fell from 13.13 to 1.83 mm² on layer 32 but grew from 0.58 to 3.79 mm²
  on layer 54.
* [Slice closing](../crates/slicer/src/geometry/fine.rs) opens holes at
  the flat minimum before contour simplification. This changes which
  shell supports the next bridge. Layer 39 bridge disagreement fell
  from 6.70 to 1.41 mm². The [bridge direction finder](../crates/slicer/src/bridge/candidates/air.rs)
  now reads the projected internal zones before surface expansion, as
  in [Studio](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/LayerRegion.cpp#L851-L861).
  It preserves the common edge of adjacent zones. One layer 2 bridge
  switched from 23.21° to 148.39° against 148.40° in Studio.
  [Solid and bridge row fitting](../crates/slicer/src/bead.rs) truncates
  the step on the 10 nm grid before positioning the first stroke.
* [Narrow strokes](../crates/slicer/src/solid/bands/junctions.rs) follow
  [Studio's skeleton traversal](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Arachne/SkeletalTrapezoidation.cpp#L913-L1086)
  to choose the first end of an open centreline and retain shallow
  changes in width through a fork. Ambiguous forks and cycles keep the
  conservative split. The recovered centre stroke on layer 72 measures
  13.49 mm against 13.19 mm in Studio.

Total path error moved from +12.40 to −15.09 mm and filament error from
−0.66 to −1.35 mm. Summing absolute errors by layer and feature instead
shows improvements from 338.4 to 288.0 mm of path and 9.66 to 9.07 mm
of filament. Net travel error grew to +160.12 mm, even as the sum of
absolute layer differences fell by 272.47 mm. The three largest
differences are layers 45 (+47.06 mm), 73 (−42.15 mm) and 86 (+37.52 mm).

Layers 34 and 43 account for 17.15 mm² of shared material assigned to
different roles. A trial carrying more precision through wall projection
put total travel within 0.09 mm but increased conflicting roles to
118.20 mm². That trial was excluded. Layer 20 still lacks 16.35 mm of
bridge path under the [existing landing checks](#sub-top-solids-supported-bridge-ends-and-top-wipes).

Both saved files passed island, span and retraction checks with the same
**95,656 deposits** and 2,415 of 2,415 planned bridge contacts.
A shutdown edit reused slice closing, bridge candidates, row fitting,
narrow strokes and wall starts on all 240 layers. Separate tests check
placement, undo, infill pitch and wall resolution. These are offline
checks. The exporter reports 440 vendor commands with opaque effects.

### Sub-top solids, supported bridge ends and top wipes

The [same 240-layer project](#directed-sparse-guides) uses Bambu Studio
02.09.02.62, an X1 Carbon with a 0.4 mm nozzle and 0.20 mm layers. The
previous column is the [preceding Studio routing result](#fitted-solids-closed-loops-and-gap-infill).
**Shorter travel** remains the default. **Studio routing** uses
`SLICER_COMPARE_STUDIO_ROUTING=1`. All distances cover the model body
between the first and last deposits. The independent readers measure both
local files against the same Studio listing.

| Model body | Previous | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,043.73 | 119,064.65 | 119,064.65 | 119,052.25 |
| Filament, mm | 3,860.02 | 3,860.70 | 3,860.70 | 3,861.36 |
| Travel, mm | 28,660.29 | 27,562.67 | 28,761.41 | 28,730.06 |
| Retraction pairs | 2,212 | 2,135 | 2,213 | 2,199 |
| Sum of absolute layer travel errors, mm | 2,072.51 | 3,923.87 | 2,036.37 | 0 |
| Sum of absolute layer retraction errors | 115 | 266 | 114 | 0 |

Nominal footprint intersection over union rose from **99.598% to 99.603%**.
The area only one listing covers fell from 192.43 to **190.05 mm²**,
with 86.70 mm² only here and 103.35 mm² only in Studio. Shared area with
different roles fell from 23.40 to 23.35 mm². The [coverage comparison](#deposited-geometry)
uses the same physical layer and role for each comparison. Different
roles can overlap. Signed differences below use local Studio routing
minus Bambu Studio.

| Feature | Footprint IoU | Extruding path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: |
| Outer wall | 99.039% | −5.93 | −0.182 |
| Inner wall | 99.197% | −1.89 | −0.061 |
| Overhang wall | 97.006% | +3.89 | +0.129 |
| Gap infill | 98.801% | +11.13 | +0.047 |
| Bridge | 98.307% | −19.62 | −1.015 |
| Floating vertical shell | 96.618% | −23.84 | −1.040 |
| Internal solid infill | 98.673% | +46.44 | +1.363 |
| Sparse infill | 99.265% | +0.15 | +0.005 |
| Bottom surface | 95.802% | +1.55 | +0.073 |
| Top surface | 99.900% | +0.52 | +0.019 |

* [Sub-top solids](../crates/slicer/src/solid/sub_top.rs) follows
  [Studio's island test](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L6002-L6076).
  On layer 42 this restores both returns around a hole under the exposed
  deck. The solid path difference went from −19.52 to +0.13 mm. Whole-layer
  footprint difference fell from 1.97 to 0.61 mm². Preserving the pass
  through [routing](../crates/slicer/src/planning/studio/fills.rs)
  brought travel on this layer from −52.34 to −2.16 mm.
* [Bridge landing](../crates/slicer/src/bridge/anchoring.rs) follows
  [Studio's anchor extension](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3312-L3332)
  when an optional end must be moved to a new crossing. Three supported
  extensions recovered 1.27 mm on layers 20 and 70. Layer 20 remains
  16.35 mm short. Three turns in the reference have no overlap under the
  endpoint check. Their closest lower sparse lines are 0.444, 0.730
  and 0.557 mm away for a combined bead radius of 0.4345 mm. Following
  the longest row to the next support would leave its bridge mask.
* [Wipe planning](../crates/slicer/src/transfer.rs) follows
  [Studio's grouped top rows](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ExtrusionEntity.hpp#L631-L680)
  where the two deposited strokes together cover the intervening movement. It extended 32 wipes
  in Studio routing and 30 in Shorter travel. Before this change, the new
  geometry and order alone put total travel within +1.64 mm, with
  2,042.75 mm of absolute layer errors. Including the supported wipes
  moved total travel to +31.35 mm and reduced absolute layer errors to
  2,036.37 mm. The independent [retraction reader](../scripts/check-x1c-retractions.py)
  reconstructs the earlier no-extrusion moves and checks their coverage.

The net extrusion error grew from −8.52 to +12.40 mm. Summing absolute
errors by physical layer and feature shows a decrease from 359.1 to
338.4 mm, with filament errors falling from 10.33 to 9.66 mm. A matched
total can hide large local errors. Travel still differs most at layers
48 (−61.57 mm), 31 (+46.00 mm) and 73 (−42.16 mm). The signed components
are +95.66 mm direct XY, −34.27 mm wiping, −113.10 mm change in departure
after wiping, +8.80 mm vertical and +74.26 mm other detours.

Layer 32 still differs by 10.37 mm² around sparse turns. Layers 34 and 43
account for 17.15 mm² of shared material assigned to different features.
Carrying more precision through shell projection fixed layer 34 in an
isolated trial but changed bridge and shell classification elsewhere.
The production pipeline retains the existing projection. A separate
trial changing XY interpolation and slice closing increased shared area
with conflicting roles to 58.86 mm².

The two local files had the same **100,870 deposits**. Both passed
island, span and retraction checks, with all 2,422 planned bridge contacts.
A shutdown edit reused solid strokes and continuity across all 240 layers.
A frame test checks pass order under both routing policies. Separate
object edits check sub-top and wipe cache reuse. These checks are offline.
The exporter reports 440 vendor commands with opaque effects.

### Fitted solids, closed loops and gap infill

This pass continues the [same offline comparison](#directed-sparse-guides).
The previous column is the [preceding Studio routing result](#wall-support-first-layer-clearance-and-directed-fills).
Both local routes use identical process settings. **Shorter travel** is
still the default. **Studio routing** uses the comparison switch
`SLICER_COMPARE_STUDIO_ROUTING=1`. The two independent listings include
the same 240 physical layers and measure the body from the first deposit
to the last.

| Model body | Previous | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 119,002.66 | 119,043.73 | 119,043.73 | 119,052.25 |
| Filament, mm | 3,859.73 | 3,860.02 | 3,860.02 | 3,861.36 |
| Travel, mm | 28,622.41 | 27,494.54 | 28,660.29 | 28,730.06 |
| Between layers, mm | 6,284.44 | 3,974.75 | 6,348.17 | 6,365.83 |
| Within layers, mm | 22,337.97 | 23,519.79 | 22,312.12 | 22,364.23 |
| Transfers | 5,644 | 5,499 | 5,730 | 5,625 |
| Retraction pairs | 2,193 | 2,134 | 2,212 | 2,199 |
| Sum of absolute layer travel errors, mm | 2,149.83 | 3,972.30 | 2,072.51 | 0 |
| Sum of absolute layer retraction errors | 124 | 267 | 115 | 0 |

Studio routing is **69.76 mm shorter** overall. The largest destination
layer differences are 48 (−61.57 mm), 42 (−52.34 mm) and 31 (+46.00 mm).
Across all layers the signed components are +23.20 mm direct XY, −62.02 mm
wiping, −114.56 mm shift in departure after wiping, +8.40 mm vertical and
+75.21 mm other detours. There are 300 spiral lifts versus 289 in Studio.
The signed retraction difference went from six fewer to **13 more** pairs.
Layer-level errors still decreased, since opposite differences cancel in
the signed total.

| Nominal footprint | Previous | Both routes |
| --- | ---: | ---: |
| Overall intersection over union | 99.577% | 99.598% |
| Only one listing covers this area | 202.52 mm² | 192.43 mm² |
| Common area assigned to different features | 23.05 mm² | 23.40 mm² |

The [footprint comparison](#deposited-geometry) found 87.07 mm² covered
only locally and 105.36 mm² only in Studio. Per-feature areas overlap.
Signed distances below use local Studio routing minus Bambu Studio.

| Feature | Previous IoU | Current IoU | Path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: | ---: |
| Outer wall | 99.039% | 99.039% | −5.93 | −0.182 |
| Inner wall | 99.195% | 99.197% | −1.89 | −0.061 |
| Overhang wall | 97.021% | 97.006% | +3.89 | +0.129 |
| Gap infill | 98.537% | 98.801% | +11.13 | +0.047 |
| Bridge | 97.801% | 98.280% | −20.89 | −1.088 |
| Floating vertical shell | 96.543% | 96.618% | −23.84 | −1.040 |
| Internal solid infill | 98.625% | 98.594% | +26.79 | +0.757 |
| Sparse infill | 99.265% | 99.265% | +0.15 | +0.005 |
| Bottom surface | 95.790% | 95.802% | +1.55 | +0.073 |
| Top surface | 99.877% | 99.900% | +0.52 | +0.019 |

The **8.52 mm** total extrusion deficit hides 359.1 mm of absolute
differences by layer and feature, down from 368.4 mm. The corresponding
absolute filament error increased from 10.25 to 10.33 mm. Two layers
account for 17.15 mm² of shared material with different labels. On layers
34 and 43, Studio assigns more of the same paths to floating shells.
On layer 42, its solid fill returns around both ends of a hole. Our
different connections leave 19.52 mm less solid extrusion. Layer 32 has
10.86 mm² of overall footprint difference, mostly from sparse turns.
Layer 20 still has 17.19 mm less bridge path with the landing checks on.

#### What the independent trials changed

* [Classic gaps](../crates/slicer/src/classic.rs) retain fine coordinates
  through the clearance test, opening and [medial-axis calculation](../crates/slicer/src/classic/axis.rs).
  [Top gap detection](../crates/slicer/src/skin/monotonic.rs) follows
  [Studio's row coverage](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp)
  with flat ends. This recovers short paths alongside the ends of rows.
  Simplifying every constant-width run reduced command count but increased
  gap footprint error, so the existing path detail remains.
* [Classic top-wall limits](../crates/slicer/src/classic/top.rs) read
  precise neighboring sections from the existing adjacent-layer window.
  The change propagates through the shell projection to bridge anchors.
  A 3–5 µm offset repeated along almost 1.5 m of parallel rows explained
  most of layer 39's bridge difference. It fell from 12.59 to 6.70 mm².
* [Solid rows](../crates/slicer/src/solid/continuity.rs) fit separate grids
  to lobes that touch at only one point. The [turn calculation](../crates/slicer/src/connect/sweep.rs)
  determines crossings on the fine grid before projecting coordinates.
  On layer 194 these rules removed an extra row caused by the new
  neighboring sections. The intermediate trial differed by 6.44 mm² on
  that layer and the integrated version differs by 0.44 mm². The same
  trial on sparse fill missed the measured block's connector coordinates
  and length cutoff. Sparse, bottom and bridge turns retain their original
  grid conventions.
* [Loop direction](../crates/slicer/src/wall_starts.rs) follows
  [Studio's extrusion convention](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp#L6571-L6575).
  The wall and gap starts own this decision. Closed variable-width loops
  stay intact through routing. Their deposit ranges let wiping and replay
  distinguish a supported forward wipe from an open stroke with close
  endpoints. The [independent reader](../scripts/check-x1c-retractions.py)
  checks the emitted feature labels, winding and wipe direction.

Both exports passed the island, span and retraction readers. They agree on
all 100,861 local deposits, with at most 0.000004 mm difference in filament
for any feature on one layer from E rounding. All 2,422 planned bridge
contacts passed. A shutdown change reused all 240 layers of perimeter
gaps, wall starts, ordering and bridge landing checks. A separate tube
test changes loop direction under both routing policies and restores the
cached original. These are offline checks. The exporter reports 440
vendor commands with opaque effects.

### Wall support, first-layer clearance and directed fills

The same [matched project](#directed-sparse-guides) and Bambu Studio
02.09.02.62 listing are used throughout. The previous run is the
[Studio routing result below](#slice-precision-bridge-anchors-and-wipes).
**Shorter travel** is the default. **Studio routing** selects the local
ordering policy with `SLICER_COMPARE_STUDIO_ROUTING=1`. All 240 physical
layers are included. Distances exclude startup, the purge approach and
shutdown.

| Model body | Previous | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 118,971.54 | 119,002.66 | 119,002.66 | 119,052.25 |
| Filament, mm | 3,857.98 | 3,859.73 | 3,859.73 | 3,861.36 |
| Travel, mm | 28,755.26 | 27,667.74 | 28,622.41 | 28,730.06 |
| Between layers, mm | 6,341.56 | 3,958.41 | 6,284.44 | 6,365.83 |
| Within layers, mm | 22,413.70 | 23,709.33 | 22,337.97 | 22,364.23 |
| Transfers | 5,631 | 5,416 | 5,644 | 5,625 |
| Retraction pairs | 2,211 | 2,137 | 2,193 | 2,199 |
| Sum of absolute layer travel errors, mm | 2,328.31 | 3,937.33 | 2,149.83 | 0 |
| Sum of absolute layer retraction errors | 150 | 282 | 124 | 0 |

The signed total travel difference **worsened from +25.21 to −107.64 mm**
with Studio routing. Summing absolute errors per destination layer gives
a 178.48 mm improvement because less error cancels between layers. The
largest remaining layer differences are 48 (−61.84 mm), 42 (−49.48 mm)
and 31 (+48.39 mm). Direct XY accounts for −29.45 mm, wipes −45.43 mm,
the shift after wiping −89.52 mm, vertical motion +0.80 mm and remaining
detours +55.96 mm. There are 298 spiral lifts versus 289 in Studio.

| Nominal footprint | Previous | Both routes |
| --- | ---: | ---: |
| Overall intersection over union | 99.512% | 99.577% |
| Only one listing covers this area | 233.72 mm² | 202.52 mm² |
| Common area assigned to different features | 90.31 mm² | 23.05 mm² |

Feature overlap uses the same [reader](#deposited-geometry). Deltas are
local Studio routing minus Bambu Studio. Each feature is compared
independently, so overlapping beads can contribute to multiple rows.

| Feature | Previous IoU | Current IoU | Path Δ, mm | Filament Δ, mm |
| --- | ---: | ---: | ---: | ---: |
| Overhang wall | 78.504% | 97.021% | +3.85 | +0.128 |
| Outer wall | 98.903% | 99.039% | −5.90 | −0.181 |
| Inner wall | 99.095% | 99.195% | −2.10 | −0.068 |
| Bottom surface | 92.445% | 95.790% | +1.45 | +0.070 |
| Bridge | 96.706% | 97.801% | −21.24 | −1.114 |
| Floating vertical shell | 94.174% | 96.543% | −26.44 | −1.073 |
| Internal solid infill | 97.650% | 98.625% | +29.62 | +0.985 |
| Gap infill | 98.323% | 98.537% | −30.13 | −0.415 |
| Sparse infill | 99.237% | 99.265% | −0.01 | 0.000 |
| Top surface | 99.877% | 99.877% | +1.32 | +0.043 |

Absolute differences summed over feature and layer pairs fell from
791.67 to 368.4 mm of path and from 23.88 to 10.25 mm of filament.
Layer 39 alone still accounts for 12.59 mm² of bridge disagreement.
On layer 20 the local bridge paths are 17.37 mm shorter. The executed
support checks remain active.

* Classic wall detection clips the raw contour against the previous
  layer expanded by nozzle radius, then projects support onto simplified
  chords. The new **Overhang beads** node uses those bands and the
  configured thin or round bridge flow. Ordering, speed and emission
  consume its results. The [perimeter generator](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PerimeterGenerator.cpp)
  also informed per-island clipping for top surfaces.
* The [first-layer correction](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ElephantFootCompensation.cpp)
  varies the inset with opposing-wall clearance and bed bead spacing.
  Fine cut vertices survive through contour closing. Shell fitting
  preserves the winding of the contour and holes.
* Bridge sweeps retain the direction of their guides. The
  [expansion mask](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3504-L3526)
  distinguishes internal and sparse regions. Reciprocal turns along a
  scanline stay together in the [bottom fill traversal](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp).
  Studio routing compares both directions for a single monotonic region
  and keeps ordering within each top pass. Multiple regions still use
  a deterministic nearest-ready choice.
* Auto lift checks clip the pre-wipe travel on the fine grid. This
  preserves a short crossing into a sloped boundary on layer 226 with
  the default route. A point touch alone does not count.

The two exported listings passed the independent island, span and
retraction readers. Both deposited the same 100,357 strokes, with all
2,424 planned bridge contacts present. Per-feature filament totals on
a layer can differ by up to 0.000004 mm between routes from rounding E.
A shutdown edit reused all 240 layers of **Wall bands** and **Overhang
beads**. These checks are offline. There are 440 vendor commands with
opaque effects and no physical print for this comparison.

### Slice precision, bridge anchors and wipes

These results compare the same [matched project](#directed-sparse-guides)
against the same Bambu Studio 02.09.02.62 listing on macOS. The reference
has 240 physical layers at 0.20 mm, Classic walls and 15% rectilinear
infill. The previous column uses the Studio routing pass described
[below](#island-ordering-and-floating-shell-paths). **Shorter travel**
remains the local default. Set `SLICER_COMPARE_STUDIO_ROUTING=1` for the
closest comparison of traversal with Studio.

| Model body | Previous | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: | ---: |
| Extruding path, mm | 118,841.13 | 118,971.54 | 118,971.54 | 119,052.25 |
| Filament, mm | 3,852.67 | 3,857.98 | 3,857.98 | 3,861.36 |
| Travel, mm | 29,502.36 | 27,761.02 | 28,755.26 | 28,730.06 |
| Between layers, mm | 6,180.30 | 3,894.89 | 6,341.56 | 6,365.83 |
| Within layers, mm | 23,322.06 | 23,866.12 | 22,413.70 | 22,364.23 |
| Transfers | 5,645 | 5,401 | 5,631 | 5,625 |
| Retraction pairs | 2,259 | 2,141 | 2,211 | 2,199 |
| Sum of absolute layer travel errors, mm | 2,716.61 | 4,007.99 | 2,328.31 | 0 |
| Sum of absolute layer retraction errors | 178 | 290 | 150 | 0 |

The **25.21 mm** excess travel with Studio routing combines **49.48 mm**
more within layers and **24.27 mm** less between them. The components
of the signed total are +96.63 mm direct XY, +3.45 mm wiping, −155.71 mm
change in departure distance after wiping, +8.00 mm vertical motion and
+72.84 mm remaining detour. The local policy chose 300 spiral lifts and
Studio chose 289. The largest travel differences are on layers 42
(−63.16 mm), 48 (−59.58 mm) and 45 (+56.68 mm). Individually matched
layer changes also merit attention. The sum of absolute straight XY
approach errors increased from 645.35 to 712.06 mm.

To reproduce the last two rows, use the [comparison reader](../crates/profiles/examples/compare_x1c.rs)
with `--listings <candidate.gcode> <studio.gcode>`. In each listing,
`gaps.by_destination_layer` assigns a transfer to the next deposit's
layer, including any wipe and lift before the layer marker. Subtract
the corresponding `travel_mm` or `retractions` entries, take absolute
values and sum over all 240 layers. This avoids cancellation between
layers. The reader excludes the purge approach and final park.

| Nominal deposited footprint | Previous | Both current routes |
| --- | ---: | ---: |
| Overall intersection over union | 99.165% | 99.512% |
| Area covered by only one listing | 400.67 mm² | 233.72 mm² |
| Common area assigned to different features | 362.33 mm² | 90.31 mm² |
| Floating vertical shell | 80.63% | 94.17% |
| Internal solid infill | 91.97% | 97.65% |
| Bridge | 93.45% | 96.71% |
| Gap infill | 97.67% | 98.32% |
| Sparse infill | 98.45% | 99.24% |
| Top surface | 99.30% | 99.88% |
| Bottom surface | 92.04% | 92.45% |
| Inner wall | 98.94% | 99.10% |
| Outer wall | 98.87% | 98.90% |
| Overhang wall | 79.43% | 78.50% |

Areas are summed over physical layers. The [footprint reader](#deposited-geometry)
uses the nominal bead widths. Absolute path differences summed over
feature and layer pairs fell from 2,589.96 to 791.67 mm. The corresponding
filament differences fell from 76.08 to 23.88 mm. Overhang wall overlap
regressed. Layers 34–36 and 71 still assign some of the same tracks to
different solid roles. On layer 39 the two bridge paths are within 0.02 mm
in total length, yet their footprints differ by about 12.6 mm².

#### What changed in the pipeline

- [Cutting and closing](../crates/slicer/src/stages.rs) store fractional
  offsets for closed contours. Classic wall offsets consume the 10 nm
  result when compensation leaves the outline intact. Consumers that read
  **Regions** can reuse a matching micrometre projection. [Gap coverage](../crates/slicer/src/classic.rs)
  follows [Studio's Classic fill boundary](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PerimeterGenerator.cpp#L1392)
  with flat ends at width transitions. The vertical shell opening uses
  the fractional pitch.
- The [surface pass](../crates/slicer/src/skin/surfaces.rs) opens exposed
  faces after applying the adjacent slice's safety offset. Top surfaces
  and external bridge anchors use [clipped expansion waves](../crates/slicer/src/geometry/fine/waves.rs).
  [External spans](../crates/slicer/src/bridge/candidates/air.rs) share
  support according to [Studio's grouping and partition rules](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/LayerRegion.cpp#L252-L758).
  For enclosed spans, signed area moments account for holes.
  [Internal bridge seeds](../crates/slicer/src/bridge/candidates.rs)
  retain short edges through closing and clipping. The row stage preserves
  the directed angle until the scan has chosen a starting corner.
- [Bridge rims](../crates/slicer/src/solid.rs) use the current partition
  and next bridge footprint, following [the support strips in PrintObject](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3640-L3658).
  Using a pre-split outline can leave a sliver of sparse material on a
  sloping edge. In the combined trial that sliver changed the classification
  of 193.88 mm of layer 191. The corrected rim leaves 0.003 mm² of shared
  area with different roles there.
- [Seam visibility](../crates/slicer/src/seam/visibility/collapse.rs)
  uses a deterministic, temporary reduced mesh for both sampling and rays.
  The source mesh still determines cuts and model validation. The reduction
  follows macOS arm64 shuffle and arithmetic conventions. Rounding may vary
  in other Studio builds.
- The [deposit plan](../crates/slicer/src/planning.rs) records extrusion
  boundaries independently of transfer decisions. [Wiping](../crates/slicer/src/transfer.rs)
  back along an open path stops at its terminal run. This removed 440.66 mm
  of travel in the isolated comparison with identical deposits and
  retraction count. Travel replay verifies the same boundary.

On layer 20 the internal bridge direction now agrees at 10°. The local
landing rule still rejects a turn that Studio takes at X115.382 Y125.443.
The nearest lower sparse line at Y126 is 0.557 mm away. The nominal radii
of the two beads sum to about 0.434 mm. We retain the endpoint contact
check and trim the optional extension. Bridge overlap on this layer rose
from 46.90% to 82.04%. Matching the direction alone leaves different paths.

The independent listing checks confirmed 100,362 matching deposits across
the two local policies. Rounding E in a different order changes the reported
filament for an individual feature on one layer by at most 0.000005 mm.
Both policies passed the island, span and retraction checks. All 2,453
planned bridge segments had contact at both ends. Editing only the shutdown
template reused slice closing, wall offsets, visibility, surfaces, bridge
rows, ordering and transfers. These are offline checks. No printer was used
for this comparison.

### Island ordering and floating shell paths

We sliced the same [matched X1C project](#directed-sparse-guides) with
both routing policies and compared the model moves against Bambu Studio
02.09.02.62. All three listings cover 240 physical layers ending at
48.00 mm. **Shorter travel** remains the default. Choose **Studio** in
**Path order** to inspect the new traversal. For the offline comparison,
use `SLICER_COMPARE_STUDIO_ROUTING=1` with `SLICER_COMPARE_GEOMETRY=1`.

| Model travel | Previous | Shorter travel | Studio routing | Bambu Studio |
| --- | ---: | ---: | ---: | ---: |
| Between layers | 4,062.33 mm | 4,007.84 mm | 6,180.30 mm | 6,365.83 mm |
| Within layers | 24,546.80 mm | 24,283.05 mm | 23,322.06 mm | 22,364.23 mm |
| Total travel | 28,609.14 mm | 28,290.89 mm | 29,502.36 mm | 28,730.06 mm |
| Transfers | 5,796 | 5,406 | 5,645 | 5,625 |
| Retraction pairs | 2,194 | 2,140 | 2,259 | 2,199 |
| Sum of absolute layer-change XY errors | 2,664.02 mm | 2,621.13 mm | 645.35 mm | 0 mm |
| Layer changes within 1 mm | 51 | 52 | 151 | 239 |

The last two rows compare the straight XY distance from the last extrusion
on one layer to the first extrusion on the next. For each of the 239
transitions, subtract Studio's distance and take the absolute value before
summing. The other distance rows include wipes and lifts. On layer 144
the new policy matches Studio's four pillar visits and 14.26 mm incoming
XY move. Layer 125 still visits the bow at a different point in the sequence.

The new policy leaves 772.30 mm extra model travel. It travels 957.83 mm
more within layers and 185.53 mm less between them. The destination alone
can hide a switch in the last feature printed on an island. Internal solid
to inner wall travel is about 344 mm higher, while gap fill to inner wall
travel is about 297 mm lower. Internal solid and gap fill remain important
for both ordering and geometry.

| Deposits | Previous | Both current routes | Bambu Studio |
| --- | ---: | ---: | ---: |
| Footprint overlap | 99.12% | 99.16% | 100% |
| Area covered by only one listing | 422.80 mm² | 400.67 mm² | 0 mm² |
| Common area assigned different roles | 490.10 mm² | 362.33 mm² | 0 mm² |
| Floating vertical shell overlap | 75.32% | 80.63% | 100% |
| Internal solid overlap | 89.94% | 91.97% | 100% |
| Gap fill overlap | 96.85% | 97.67% | 100% |
| Bridge overlap | 93.27% | 93.45% | 100% |
| Bottom surface overlap | 92.32% | 92.04% | 100% |
| Extruding path | 118,991.51 mm | 118,841.13 mm | 119,052.25 mm |
| Filament | 3,855.91 mm | 3,852.67 mm | 3,861.36 mm |

Net extrusion and filament errors grew. Summing absolute differences over
individual feature and layer pairs gives a different picture. Path error
fell from 3,214.97 to 2,589.96 mm and filament error from 96.45 to 76.08 mm.
On layer 189 we now classify 168.45 mm of floating shell against Studio's
168.34 mm. On layer 12 we classify 61.5 mm as floating where Studio reports
none. Layer 20 remains the largest footprint mismatch at 36.14 mm².
Its main bridge runs at 18° here and approximately 10° in Studio.

#### How the order is derived

* [Island order](../crates/slicer/src/planning/studio.rs) applies
  [Layer::make_slices](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Layer.cpp#L47-L74)
  to normalized slice contours. [Order paths](../crates/slicer/src/planning/studio/fills.rs)
  visits nested walls and groups fill using the smallest containing island
  first. The [endpoint search](../crates/slicer/src/planning/studio/chain.rs)
  follows [ShortestPath.cpp](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ShortestPath.cpp#L67-L394).
  A standalone comparison of that routine against its C++ counterpart
  matched all 6,000 generated cases, including ties, coincident endpoints,
  locked collections and optional starting points.
* [Classic](../crates/slicer/src/classic.rs) snaps the inner wall after
  both offsets, keeping the scan opening for seam ownership. A steep
  [taper](../crates/slicer/src/bead.rs) starts a separate width run before
  subdivision. Only open perimeter gaps expose their width runs individually.
* A [0.1 µm contact test](../crates/slicer/src/geometry.rs) follows
  [Fill.cpp](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L558-L603).
  Within floating bands, [adjacent insets](../crates/slicer/src/solid/bands/ordering.rs)
  follow [WallToolPaths::getRegionOrder](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Arachne/WallToolPaths.cpp#L815-L899)
  and [the floating traversal](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillFloatingConcentric.cpp#L806-L878).
  The five transverse replacements still protect long spans. Their open
  strokes can be ordered independently within a single pass even though
  they use the vertical shell speed. This removed 331 mm of travel versus
  locking those strokes in generation order.

The independent listing reader reproduced each comparison on all 240
layers. The separate `--same-deposits` check matched all 100,278 deposited
segments between our default export and the Studio routing preview,
including width, role, multiplicity and directed walls. Per-layer feature
filament sums differ by at most 0.000003 mm from carrying E rounding
between moves. Both local routes have the same total filament. All 2,595
bridge moves had contact at both ends, with no detached or cantilever
layers. The longest independently sampled free line span was 12.99 mm.
Editing the shutdown procedure reused all 240 island orders, wall layers,
narrow strokes, shell seams and path orders. All checks were offline.

### Shell partition and Classic wall spacing

This pass uses the same [matched reference](#directed-sparse-guides),
model and 240 physical layers. The [footprint comparison](#deposited-geometry)
measures the union of deposited beads on each layer. Travel and filament
are measured separately from the model body.

| Model body | Directed guides | Revised shell and walls | Studio |
| --- | ---: | ---: | ---: |
| Footprint overlap | 99.07% | 99.12% | 100% |
| Area covered by only one listing | 447.41 mm² | 422.80 mm² | 0 mm² |
| Common area assigned different roles | 583.80 mm² | 490.10 mm² | 0 mm² |
| Bridge footprint overlap | 90.80% | 93.27% | 100% |
| Sparse infill overlap | 98.31% | 98.38% | 100% |
| Floating vertical shell overlap | 72.22% | 75.32% | 100% |
| Internal solid overlap | 88.44% | 89.94% | 100% |
| Bridge path | 4,903.38 mm | 4,902.36 mm | 4,923.82 mm |
| Bridge filament | 224.48 mm | 223.72 mm | 226.35 mm |
| Extruding path | 118,897.90 mm | 118,991.51 mm | 119,052.25 mm |
| Filament | 3,853.90 mm | 3,855.91 mm | 3,861.36 mm |
| Travel | 28,844.24 mm | 28,609.14 mm | 28,730.06 mm |
| Retraction pairs | 2,200 | 2,194 | 2,199 |

[Studio's vertical shell pass](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L2729-L2762)
uses one regularized outline for the intersection and the difference.
Subtracting the already clipped and rounded intersection can join two
pockets along a sloping edge. The minimum sparse area check then sees
a single large island. The [shell stage](../crates/slicer/src/shell.rs)
now returns both the added solid and the sparse remainder from the
original outline. The reinforcement stage retains existing solids.
Slices shows only the added material and reports both areas.

On layer 188 the extra solid changes the candidates and guides for the
roof bridge. Its direction moves from 85.42° to 106.44° against about
106.88° in Studio. Bridge overlap there rises from 43.79% to 81.27%,
on layer 189 from 68.09% to 92.73% and on layer 191 from 82.18% to
99.82%. Layer 20 remains the largest overall footprint difference at
37.05 mm². Its main bridge is at 18° against Studio's 10°.

[Classic wall placement](../crates/slicer/src/classic.rs) carries
[Studio's scaled spacing](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Flow.hpp#L62-L68)
through the [opening for inner walls](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PerimeterGenerator.cpp#L1029-L1058),
including the trial wall used to find gaps. At 0.20 mm layer height,
0.42 and 0.45 mm rounded beads give a centre distance of 392.07 µm.
Vertices still snap to our micrometre grid. Gap boundaries bisect the
grid pitches and retain a one-unit clipping guard. The [six-rib
fixture](#narrow-wall-comparison) keeps its 0.432 mm centre bead.

The 120.92 mm net travel shortfall hides opposing route differences.
Across the 239 layer changes the local file travels 2,303.49 mm less.
Within layers it travels 2,182.58 mm more. It has 5,796 transfers against
5,625 in Studio, including 721 gap-to-gap transfers against 552.
The bridge footprint improves even as its filament shortfall grows from
1.86 to 2.63 mm. Comparing just travel or just coverage misses these
differences.

The oblique-cut test isolates a 7.049 mm² pocket. A second test projects
a stripe across a through-hole. An object-specific minimum area edit
reuses the unedited object's partition, and undo reuses both partitions.
The shutdown procedure edit reused all 240 results for each of inner
walls, perimeter gaps, shell partition and reinforcement.

The standalone export and comparison run agreed on all 240 layers by
feature, travel and retraction totals. Independent readers found 103,602
deposits, no detached or cantilever layers, 1,883 slopes and 311 spirals.
The longest sampled free line span was 12.99 mm. All 2,583 bridge moves
had contact at both ends. Replay left 440 vendor commands opaque. These
are offline checks only.

### Directed sparse guides

We compared another local export with the same Studio 02.09.02.62
listing, settings and 240 physical layers used for [the wipe
comparison](#wall-loop-wipes). The [footprint metric](#deposited-geometry)
uses deposited bead area. Angle agreement alone does not establish a
match in bead width, extent, routing or material.

| Model body | Previous | Directed guides | Studio |
| --- | ---: | ---: | ---: |
| Footprint overlap | 99.03% | 99.07% | 100% |
| Area covered by only one listing | 464.90 mm² | 447.41 mm² | 0 mm² |
| Common area assigned different roles | 575.65 mm² | 583.80 mm² | 0 mm² |
| Bridge footprint overlap | 89.91% | 90.80% | 100% |
| Sparse infill overlap | 98.18% | 98.31% | 100% |
| Floating vertical shell overlap | 72.63% | 72.22% | 100% |
| Internal solid overlap | 88.67% | 88.44% | 100% |
| Bridge path | 4,876.62 mm | 4,903.38 mm | 4,923.82 mm |
| Bridge filament | 223.38 mm | 224.48 mm | 226.35 mm |
| Extruding path | 118,876.64 mm | 118,897.90 mm | 119,052.25 mm |
| Filament | 3,852.90 mm | 3,853.90 mm | 3,861.36 mm |
| Travel | 28,819.08 mm | 28,844.24 mm | 28,730.06 mm |
| Retraction pairs | 2,199 | 2,200 | 2,199 |

On layer 70, two provisional chains from layer 69 produced 16 clipped
guide segments and 22 direction samples. The two angles changed from
64.29° and 54.29° to 112.50° and 18.29°. Studio's long deposited
segments measure about 115.7° and 18.3°. Bridge overlap rose from
54.73% to 72.78% there and from 86.17% to 92.88% on layer 71.
The new bridge footprints also affect which lower areas need solid
rims. Travel increased by 25.17 mm and the area with conflicting roles
grew by 8.15 mm². The same 5,770 gaps between extrusion runs now
span 13.37 mm more in straight XY distance. The change in departure
position after wiping accounts for a further 10.29 mm. Wiping,
vertical motion and other detours account for the remainder.

The largest remaining footprint difference is layer 20
at 37.04 mm². The dominant bridge there is still 18° versus Studio's
10°. Layer 188 is about 85.4° versus 106.9°.

[Studio's direction vote](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L3177-L3259)
distinguishes horizontal headings of 0° and 180°. The
[guide clipper](../crates/slicer/src/bridge/expansion/guides.rs) follows
the [open path sweep](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/clipper/clipper.cpp#L860-L962)
on provisional chains. The [nearest segment index](../crates/slicer/src/bridge/expansion/index.rs)
uses [Studio's traversal order](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/AABBTreeIndirect.hpp#L585-L650)
to settle equal distances at a turn. Both live inside the per-layer
bridge expansion stage. Only its bounded footprint history feeds the
next layer. The object grid remains in micrometres, and local span
guards still apply. The inspection counts describe available anchors
and votes, including candidates filtered out later.

A shutdown template edit reused all 240 results at each of the
candidate, area, row and landing stages, and all 239 requested lower
guide layers. A fixed angle bypassed the vote and reused the provisional
chains in the block test. Undo restored the original G-code.

The standalone export and the comparison run agreed on every layer's
geometry, total travel and retraction count. All 2,576 bridge moves
had contact at both ends. The independent scripts found 103,387 deposits,
no detached or cantilever layers, 1,892 slopes and 308 spirals.
The longest sampled free line span was 12.99 mm. Replay leaves
440 vendor commands opaque. These are offline checks only.

### Wall loop wipes

This pass keeps every extrusion and route choice from the [variable-width
comparison](#variable-width-narrow-solids). It changes only how the
nozzle leaves a completed perimeter during retraction. The result is
**28,819.08 mm of model travel**, 156.24 mm less than the preceding
pass and 89.02 mm more than Studio. All three listings contain 2,199
retraction pairs. The two local runs have identical geometry reports
for all 240 layers, including per-feature footprints, extruding distance
and filament.

[Studio's loop extrusion](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp#L6728-L6740)
keeps the contour in print order, while its open strokes reverse.
[Wipe::wipe](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp#L475-L519)
starts at the actual tip after clipping the seam. The Rust [deposit
plan](../crates/slicer/src/planning.rs) records ranges for individual
perimeters. The [wipe stage](../crates/slicer/src/transfer.rs) follows
the loop only if it occupies the entire preceding stroke and its end
lies inside the start cap of the first deposited bead. This bounds
the initial chord to the deposited footprint. An open stroke, ambiguous
join or wider seam keeps the reverse wipe. The existing proportional
withdrawal and stationary finish remain in effect on short strokes.

The independent [listing comparison](../crates/profiles/examples/compare_x1c.rs)
now breaks down the distance between successive extrusions. The signed
change after wiping is the straight XY distance from the new departure
to the destination minus the original straight distance. Vertical motion
excludes helical arcs. The last component includes the extra length of
slopes, spirals and any other detours. The five rows add to the measured
travel before rounding.

| Model travel in mm | Local | Studio | Local minus Studio |
| --- | ---: | ---: | ---: |
| Original XY gaps | 21,453.27 | 21,721.90 | −268.63 |
| Wipe motion with negative E | 3,822.11 | 3,405.08 | +417.04 |
| Change in XY distance after wiping | 305.84 | 500.69 | −194.85 |
| Vertical legs | 831.80 | 828.60 | +3.20 |
| Remaining detour | 2,406.05 | 2,273.79 | +132.26 |
| Total travel | 28,819.08 | 28,730.06 | +89.02 |

The direction change shortened the distance *after* a wipe. It barely
changed the length wiped. Retractions follow different extrusion roles
in the two files, so they have different amounts of material available
for wiping. There are also 5,770 gaps between extrusion runs here and
5,625 in Studio.

The [independent audit](../scripts/check-x1c-retractions.py) confirmed
720 forward wall wipes, 1,479 reverse wipes, 1,891 slopes and 308
spirals. It rejected a test copy whose first forward move was directed
backwards. Both listing reads agreed on travel, retractions and geometry.
All 2,585 bridge lines had contact at both ends. The X1C export passed
the offline checks, including 103,411 deposits and no detached or
cantilever layers. Replay leaves 440 vendor commands opaque. No print
was sent.

With `SLICER_COMPARE_CACHE=1`, changing only the shutdown template
reused all 240 narrow stroke, solid stroke, continuity and seam outputs,
as well as the wipe paths, retraction decisions and transfers. A wipe
distance edit reuses deposits, decisions and Auto crossing tests.

### Variable-width narrow solids

We re-sliced the same STL against the same matched Studio listing and
settings as [the preceding comparison](#matched-surfaces-bridges-and-gap-fill).
All geometry totals cover the same 240 physical layers. The [footprint
metric](#deposited-geometry) combines the areas before dividing.

| Model body | Previous | Variable-width solids | Studio 02.09.02.62 |
| --- | ---: | ---: | ---: |
| Footprint overlap | 98.96% | 99.03% | 100% |
| Area covered by only one listing | 499.22 mm² | 464.90 mm² | 0 mm² |
| Common area assigned different roles | 574.71 mm² | 575.65 mm² | 0 mm² |
| Extruding path | 119,215.11 mm | 118,876.64 mm | 119,052.25 mm |
| Filament | 3,860.51 mm | 3,852.90 mm | 3,861.36 mm |
| Travel | 28,715.15 mm | 28,975.32 mm | 28,730.06 mm |
| Retraction pairs | 2,202 | 2,199 | 2,199 |

| Footprint | Previous overlap | Current overlap | Extrusion distance minus Studio | Filament minus Studio |
| --- | ---: | ---: | ---: | ---: |
| Internal solid infill | 88.25% | 88.67% | −410.57 mm | −11.58 mm |
| Floating vertical shell | 71.59% | 72.63% | +267.54 mm | +6.93 mm |
| Bridge | 89.94% | 89.91% | −47.20 mm | −2.97 mm |
| Outer wall | 98.86% | 98.86% | +30.11 mm | +0.96 mm |
| Overhang wall | 79.34% | 79.34% | −27.69 mm | −1.25 mm |
| Inner wall | 98.91% | 98.91% | +20.52 mm | +0.67 mm |
| Bottom surface | 92.31% | 92.31% | −18.62 mm | −0.74 mm |
| Gap infill | 96.85% | 96.85% | +15.30 mm | −0.31 mm |
| Sparse infill | 98.18% | 98.18% | −8.23 mm | −0.27 mm |
| Top surface | 99.30% | 99.30% | +3.22 mm | +0.10 mm |

The readings show a tradeoff. The mismatch fell by 34.32 mm² and
retraction counts agree. The absolute errors in extrusion distance,
filament use and travel grew. Of the 47,516.36 mm² deposited by both
listings, 575.65 mm² carries different roles. Some entire hull strips
change roles when the lower sparse boundary touches them. Layer 35 has
about 69 mm of buried solid here and 70 mm of floating shell in Studio.
The largest total footprint differences are still on bridge layers
20 (37.0 mm²) and 70 (28.7 mm²).

#### How to inspect this pass

1. **Narrow strokes** exposes the [bead generator](../crates/slicer/src/solid/bands.rs)
   shared by [buried solids](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillConcentricInternal.cpp#L12-L94)
   and [floating shells](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillFloatingConcentric.cpp#L879-L939).
   The [outline](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Arachne/WallToolPaths.cpp#L440-L540)
   is opened and closed before constructing segment bisectors. The
   Rust implementation pairs outer beads, fits the centre, follows
   short bends and stitches paths by inset. It uses a reduced transition
   model and a micrometre output grid. Of 568 islands, 529 used variable
   widths, 9 took the offset fallback and 30 fell below the feature or
   area threshold. No layer below, placement or travel setting enters
   this stage.
2. **Solid strokes** assigns support roles. For long edges the generator
   checks the footprint of actual sparse strands below before substituting
   transverse strokes. On this run five islands needed that fallback
   (layers 73, 75, 79, 83 and 87), down from 18 with the sparse mask
   alone. The export span limit is unchanged.
3. **Shell seams** clips the ends of the thick polylines. **Order paths**
   tests [Studio's greedy traversal of openings](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ShortestPath.hpp#L28-L40)
   inside each independent buried island. It keeps both visit endpoints,
   checks the links to its neighbours and preserves floating inset order.
   The supported start policy and the choice to keep the nearest local
   seam differ from Studio in some cases.

Travel includes the wipe and lift paths. The endpoint gaps alone total
21,453.27 mm here and 21,721.90 mm in Studio. The additional distance
beyond those gaps differs by +513.89 mm. The independent reader sees
308 spiral lifts here and 289 in Studio. It attributes 2,291 mm less
travel to layer changes, 1,316 mm less from gap infill to inner walls,
937 mm more from outer to inner walls and 850 mm more from outer walls
to gap infill. Matching retraction counts does not establish that the
retractions occur at the same locations.

The same [comparison commands](../README.md#comparing-a-reference-slice)
and layer selection as below reproduce this measurement. The saved
X1C export and the comparison run agreed on footprint totals, travel
and retraction counts. All 2,585 bridge lines had both landings.
Independent checks counted 103,411 deposits and 2,199 wipes, including
1,891 sloped and 308 spiral lifts. There were no detached or cantilever
layers. The longest sampled unsupported fill span was 12.993 mm and
the plan reported 13.001 mm. The export passed its offline gates.
Firmware effects for 440 vendor commands remain opaque. No print was sent.

### Matched surfaces, bridges and gap fill

This iteration uses the [bridge port](#studio-bridge-generation) below as
its baseline. We kept Studio's matched listing, aligned seams, 15% sparse
Rectilinear at 0°, 15% infill overlap and Auto lift. The independent
reader measures the model body at the same 240 physical layer heights.
Each footprint percentage is the sum of intersection areas divided by
the sum of union areas, using the [same bead reconstruction](#deposited-geometry)
for both listings. The Studio column compares the reference to itself.

| Model body | Bridge port | This iteration | Studio 02.09.02.62 |
| --- | ---: | ---: | ---: |
| Footprint overlap | 96.33% | 98.96% | 100% |
| Area covered by only one listing | 1,774.09 mm² | 499.22 mm² | 0 mm² |
| Common area assigned different roles | 4,282.95 mm² | 574.71 mm² | 0 mm² |
| Extruding path | 116,916.30 mm | 119,215.11 mm | 119,052.25 mm |
| Filament | 3,794.43 mm | 3,860.51 mm | 3,861.36 mm |
| Travel | 28,154.48 mm | 28,715.15 mm | 28,730.06 mm |
| Retraction pairs | 1,973 | 2,202 | 2,199 |
| Bridge path | 4,351.20 mm | 4,876.70 mm | 4,923.82 mm |
| Bridge filament | 196.44 mm | 223.38 mm | 226.35 mm |

| Footprint overlap with Studio | Bridge port | This iteration | Area in only one footprint for this role |
| --- | ---: | ---: | ---: |
| Outer wall | 98.75% | 98.86% | 156.35 mm² |
| Inner wall | 92.16% | 98.91% | 146.99 mm² |
| Overhang wall | 78.87% | 79.34% | 20.39 mm² |
| Gap infill | 88.03% | 96.85% | 109.08 mm² |
| Sparse infill | 91.31% | 98.18% | 137.88 mm² |
| Internal solid infill | 50.63% | 88.25% | 772.02 mm² |
| Floating vertical shell | 31.16% | 71.59% | 712.07 mm² |
| Bridge | 68.86% | 89.94% | 206.28 mm² |
| Top surface | 37.73% | 99.30% | 15.02 mm² |
| Bottom surface | 16.59% | 92.31% | 15.26 mm² |

Role differences can include material covered by another role in the
other listing. Summing that column double counts some changes. Across
all features we cover 47,494.64 mm² together, 197.71 mm² only here and
301.52 mm² only in Studio.

#### How the stages changed

- [Contour closing](../crates/slicer/src/geometry.rs) precedes wall offsets.
  [Top wall limits](../crates/slicer/src/classic/top.rs) read the first
  loop and neighbouring contours. The [surface stages](../crates/slicer/src/skin/surfaces.rs)
  keep exposed top and bottom faces separate from covered solid, even
  where reinforcement and small infill regions make the layer solid.
  This accounts for a large part of the change in feature labels.
- [Top lines](../crates/slicer/src/skin/monotonic.rs) retain residual
  gap tracks. [Bottom and solid rows](../crates/slicer/src/solid/continuity.rs)
  fit a grid to each island. Their fitted widths and continuous chains
  survive routing. The [monotonic order](../crates/slicer/src/skin/traversal.rs)
  resolves splits and merges deterministically. Vertical strips that fit
  one bead can use a variable width centreline. Wider strips still use
  concentric offsets, so this covers only part of Studio's variable
  width behaviour.
- [Bridge generation](../README.md#bridges) uses directed lower guides,
  preceding solid and sparse masks, and prior bridge footprints. Landing
  checks can read actual accepted tracks on the layer below. The local
  tie-break for ambiguous directions and the guard against turning
  parallel to the guides can choose different angles from Studio.
- [Gap axes](../crates/slicer/src/classic/axis.rs) now follow the sole
  unvisited branch at a junction, matching [Studio's traversal](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Geometry/MedialAxis.cpp#L543-L586).
  Changing that traversal alone moved gap infill from
  1,294 to 1,641 runs (Studio 1,579). Which branches survive changes
  the footprint subtracted from the remaining fill and the guides on
  later layers. Routing, retraction and G-code consume the new paths
  through their existing inputs.
- [Shell seams](../crates/slicer/src/solid/floating.rs) use [Studio's supported runs](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillFloatingConcentric.cpp#L505-L602)
  for partially supported floating loops. The first loop starts at the
  longest run, later loops at a nearby run. We keep the nearest local
  start for fully supported loops. This removed three more retractions
  and 6.62 mm of travel. The total travel difference grew from 8.29 mm
  to 14.91 mm while the number of excess retractions fell from six to three.

#### Remaining differences

Layer 39 now has 97.74% bridge overlap. The largest areas covered by
only one slicer are on layers 20 (37.0 mm²) and 70 (28.7 mm²).
On layer 20 the dominant bridge angles are 18° here and 10° in Studio.
On layer 188 they are 84° and 107°. The differing paths on layer 188
also change the supports for 189. Floating shells and internal solids
remain the largest feature disagreements.

Travel is 14.91 mm shorter in total. The listing reader assigns 2,254 mm
less to layer changes and 1,253 mm less to gap-to-inner-wall transfers.
It finds 971 mm more from outer to inner walls and 862 mm more from outer
walls to gap infill. These and other changes offset one another. Inspect
`transfers_by_feature` in the [comparison](../README.md#comparing-a-reference-slice)
to distinguish the routes. The two files also have different segmentation
and arc use, with 107,867 and 50,119 deposition moves respectively.

To reproduce, use the same matched reference and run the comparison with
`SLICER_COMPARE_GEOMETRY=1` and layers `1 2 3 4 20 29 30 39 40 43 70 71 75
78 89 99 184 187 188 189 190 191 192 193 194 195 240`. The selection
limits polygon details only. Compare the saved export again with
`--listings`. Both reads agreed on the geometry totals, travel and
retraction counts. All 2,588 bridge moves passed the landing check.
The independent island reader found no detached or cantilever layers
and a maximum reach of 0.868 mm. The independent retraction reader
matched 2,202 wipes, 1,900 sloped lifts and 302 spiral lifts.
The X1C export passed the offline gates. Replay leaves 440 vendor
command effects opaque. This revision has not been printed.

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

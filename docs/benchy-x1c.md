# 3DBenchy on the X1 Carbon

The same upright, unscaled 225,706-triangle STL was sliced here and with
Bambu Studio 02.09.02.62 using its [command line](https://github.com/bambulab/BambuStudio/wiki/Command-Line-Usage).
Both runs used the installed X1 Carbon 0.4 mm nozzle, 0.20 mm Standard and
Bambu PLA Basic presets, textured PEI, two classic walls, 15% sparse infill,
five top layers and three bottom layers. Both produced 240 layers ending at
48 mm. The Y midpoint of the deposited endpoints was 130 mm here and
128 mm in Studio. Translation does not change any of the distances below.

## Model motion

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

## Why the deck is one layer apart

The STL has a broad horizontal face at Z = 8.500 mm. This is the centre
of layer 43, whose top is 8.600 mm. Our [mesh intersection rule](../crates/mesh/src/slice.rs#L273)
excludes triangles that end exactly on the cutting plane. On the original
mesh our five deck skin layers are 38–42. Studio produces a bridge, three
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
The geometry kernel and the original STL were left unchanged.

## Other differences

- **Walls** account for 197,190 of our 197,347 very short deposits.
  Our wall paths use 327,767 moves for about 64 m. Studio's inner, outer
  and overhang walls use 30,212 moves for about 63 m. Disabling arc fitting
  alone still leaves a 4.18× difference in overall depositing move count.
  A useful next test would simplify wall polylines under a measured contour
  error bound before fitting arcs.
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
  each fill type. Measuring the effect of connecting adjacent fill lines and
  choosing nearby path starts would separate routing costs from geometry.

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

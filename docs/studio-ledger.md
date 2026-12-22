# Studio port ledger

Ports of Bambu Studio 02.09.02.62 for the
[fixture configuration](studio-parity.md#scope), in execution order. Layers
are those of 107 fixtures whose result equals Studio's bit by bit, given
the state that Studio had at that point. `crates/studio/examples/parity.rs`
makes the comparison.

| Studio | Ours | Equal layers |
|---|---|---:|
| Clipper 6, `ClipperUtils`, `ShortestPath` | `clipper6` | golden data |
| `TriangleMesh`, admesh | `mesh/src/studio/{admesh,its}.rs` | golden data |
| `slice_mesh`: planes, chaining, loops | `mesh/src/studio/sections.rs` | 8,533 of 8,533 |
| `slice_mesh_ex`, closing, simplification | `studio/slices.rs` | 8,533 of 8,533 |
| `elephant_foot_compensation` | `studio/elephant_foot.rs` | 107 of 107 |
| `fix_slicing_errors`, first layers | `studio/slices.rs` | 8,533 of 8,533 |
| `arrange` for one part | `studio/arrange.rs` | 107 of 107 |
| `make_brim`, automatic | `studio/brim.rs` | 107 of 107 |
| `PerimeterGenerator::process_classic`, overhangs, gap fill | `studio/{walls,overhang,medial_axis,thick,voronoi}.rs` | 8,533 of 8,533 |
| `ArcFitter` | `studio/arcs.rs` | 8,533 of 8,533 |
| `detect_surfaces_type`, `prepare_fill_surfaces` | `studio/surfaces.rs` | 8,533 of 8,533 |
| `discover_vertical_shells`, `discover_horizontal_shells` | `studio/surfaces.rs` | 8,533 of 8,533 |
| `process_external_surfaces`, bridge direction | `studio/{external,expansion,bridge_direction}.rs` | 8,533 of 8,533 |
| `bridge_over_infill` | `studio/infill_bridges.rs` | 8,533 of 8,533 |
| `discover_sub_top_surfaces` | `studio/surfaces.rs` | 8,533 of 8,533 |
| `group_fills` | `studio/fill/group.rs` | 8,533 of 8,533 |
| `FillRectilinear`, `FillMonotonic`, `FillMonotonicLineWGapFill` | `studio/fill/{scan,rectilinear,monotonic,top}.rs` | all |
| `FillConcentricInternal`, Arachne | `studio/{fill/concentric,arachne}.rs` | all |
| `FillFloatingConcentric` | `studio/fill/floating.rs` | 4,116 of 4,136 |
| `SeamPlacer`: visibility, candidates, alignment, placement | `studio/seam.rs` | 8,533 of 8,533 |
| `process_layer`, `extrude_loop`, `extrude_infill`: order | `studio/order.rs` | 8,533 of 8,533 |
| `travel_to`, `needs_retraction`, `retract`, `Wipe`, lifts | `studio/motion.rs` | 8,524 of 8,524 |
| `_extrude`: speeds, `smooth_speed_discontinuity_area` | `studio/speed.rs` | 8,524 of 8,524 |
| `CoolingBuffer` | `studio/cooling.rs` | 8,524 of 8,524 |
| `_do_export`: `m_layer_count` | `slicer/src/procedures/extent.rs` | all |
| `first_layer_projection`, `m_first_layer_convex_hull` | `slicer/src/procedures/extent.rs`, `studio/brim.rs` | all |
| `get_outer_wall_volumetric_speed` | `profiles/src/procedures.rs` | all |
| `GCodeProcessor`: times, `M73` | `studio/estimate.rs` | 107 of 107 |

Paths under `studio/` are in `crates/studio/src`. The three rows before
the last give values to the printer's G-code templates, whose 213,103 lines in
the 107 listings [equal Studio's](studio-parity.md#check-it). The templates of the
fixture configuration do not use `max_print_z`, which is ported as well.

`crates/studio/examples/estimate.rs` checks the last row: it takes the time
marks out of Studio's listings, estimates the times and expects the same file
again. The slicer does not use this estimate yet.

## Differences that remain

- **Floating shells on 19 layers of seven fixtures.** Studio looks for
  crossings in points that it has already freed. In shells of more than 128
  points the result depends on a memory address and changes from run to
  run. Ours is always the same.
- **Start of the print.** The approach to the first point has the same
  moves and stands before the layer tag instead of behind it. Z moves at
  the axis limit.
- **End of the print.** Studio wipes, retracts and lifts after the last
  line. Then its end G-code retracts again. Ours leaves the retraction to
  the end G-code.
- **Steps under 1 µm.** Studio writes some of them as lines of their own
  with no or almost no filament. Ours joins them with the next line.
- **Offset of a lone part.** On `twentieth-port-wedge` Studio's search ends
  one unit of 10 nm short in Y as well as in X. The print truncates both
  offsets to the same unit. Only the leveling rectangle could show the
  difference, and it prints fewer digits.
- **Several parts.** Studio's arranger is ported for one part. It neither
  searches for a better place nor avoids excluded areas. More parts go on
  our own grid.

## What Studio does by accident

The ports keep these, because they decide paths.

- Two reads of freed memory have the values that macOS leaves there: the
  crossings of a floating shell and the support of a tapering line.
- A string of seams leaves out the layer below its start if the way up ends
  before the top.
- Collapsing edges of the visibility mesh never updates triangle 0.
- Cooling takes the last extruded amount for the length of a line that does
  not move.
- The repair of a Voronoi diagram examines the defective one again after
  its first attempt, and so goes on to the second angle.
- On the plate, a lone part is up to one unit off the centre.
- The marks count G1, G2 and G3, but their times also G0 and G28. So every
  mark lags behind by those moves.
- A pause counts for the first move that is still in the queue, although the
  printer waits behind the last one.
- `M221 S`, which saves the flow, reads as a flow of zero. From there on
  nothing limits the speed of the filament.

## Not ported

Settings that the ports do not cover, such as other seams, keep our own
algorithms for the whole plate. Of some settings below the import only says
that they are unsupported, and the slice goes on without them: an imported
gyroid infill prints as zig-zag. These parts of Studio have no port:

- Arachne walls, supports, several materials, painted parts, negative
  volumes, spiral vase, fuzzy skin and scarf seams
- Seams other than aligned, wall orders other than inner first
- Infill patterns other than zig-zag, monotonic and concentric
- Brims other than automatic
- Cooling that slows all walls alike
- Times for the silent mode, for several nozzles, for flavours other than
  Marlin and for `;VG1`, the moves in the filament change of newer printers
  such as the P2S

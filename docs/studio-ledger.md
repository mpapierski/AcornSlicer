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
| `layer_height_profile_from_ranges`, `generate_object_layers` | `mesh/src/studio/layers.rs` | 8,533 of 8,533 |
| `slice_mesh`: planes, chaining, loops | `mesh/src/studio/sections.rs` | 8,533 of 8,533 |
| `slice_mesh_ex`, closing, simplification | `studio/slices.rs` | 8,533 of 8,533 |
| `elephant_foot_compensation` | `studio/elephant_foot.rs` | 107 of 107 |
| `fix_slicing_errors`, first layers | `studio/slices.rs` | 8,533 of 8,533 |
| `arrange` for one part, NLopt's `LN_SBPLX` | `studio/arrange.rs` | 107 of 107 |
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
| `FillFloatingConcentric` | `studio/fill/floating.rs` | 4,136 of 4,136 |
| `FillGrid`, `FillGyroid`, `connect_infill`, `EdgeGrid` | `studio/fill/{grid,gyroid,connect}.rs`, `studio/edge_grid.rs` | [other settings](studio-parity.md#other-settings) |
| `SeamPlacer`: visibility, candidates, alignment, placement | `studio/seam.rs` | 8,533 of 8,533 |
| `process_layer`, `extrude_loop`, `extrude_infill`: order | `studio/order.rs` | 8,533 of 8,533 |
| `chain_print_object_instances` | `slicer/src/native/route.rs` | [several parts](studio-parity.md#several-parts) |
| `set_object_info`, `get_labeled_id`: `M624`, `M625`, `M639` | `studio/labels.rs`, `studio/motion.rs` | [several parts](studio-parity.md#several-parts) |
| `travel_to`, `needs_retraction`, `retract`, `Wipe`, lifts | `studio/motion.rs` | 8,524 of 8,524 |
| `_extrude`: speeds, those of small loops, `smooth_speed_discontinuity_area` | `studio/speed.rs` | 8,524 of 8,524 |
| `CoolingBuffer` | `studio/cooling.rs` | 8,524 of 8,524 |
| `_do_export`: `m_layer_count` | `slicer/src/procedures/extent.rs` | all |
| `first_layer_projection`, `m_first_layer_convex_hull` | `slicer/src/procedures/extent.rs`, `studio/brim.rs` | all |
| `get_outer_wall_volumetric_speed` | `profiles/src/procedures.rs` | all |
| `GCodeProcessor`: times, `M73` | `studio/estimate.rs` | 107 of 107 |

Paths under `studio/` are in `crates/studio/src`. The three rows before
the last give values to the printer's G-code templates, whose 221,627 lines in
the 107 listings [equal Studio's](studio-parity.md#check-it). The templates of the
fixture configuration do not use `max_print_z`, which is ported as well.

`crates/studio/examples/estimate.rs` checks the last row by itself: it takes the
time marks out of Studio's listings, estimates the times and expects the same
file again.

## Differences that remain

- **Floating shells on 19 layers of seven fixtures.** Studio looks for
  crossings in points that it has already freed. In shells of more than 128
  points the result depends on a memory address and changes from run to
  run. Ours is always the same, and equal to `studio-defined`. The installed
  Studio and `studio-oracle` can differ in 20 of the 4,136 fills.
- **Time-lapse.** Studio always writes the printer's hook for it. We do only
  with **Time-lapse** on, which the X1C export refuses. On a plate with several
  parts Studio's labels around the hook are always there.
- **Turned parts.** If the outline of a part, made 1 mm wider all around, is
  more than 2 mm longer than the bed, Studio also tries the part turned, with
  the smallest box around it upright. It keeps that if the part then comes
  closer to the corner of the bed. Sharp corners get more than 1 mm wider, so
  it can happen to parts some tenths of a millimetre shorter than the bed,
  which would fit as they are. `arrange::place` gives Studio's angle and
  offset, but an object on our plate has no angle. It stays as it is, in the
  middle of the bed. One that only fits turned counts as too large.
- **Corners of a part.** Studio's arranger takes them from the convex hull by
  Qhull, which rounds and then merges what is flat. Ours has Qhull's limits
  for flat, but computes the sides exactly. On the fixtures and 1,108 other
  parts, most of them turned or scaled, both have the same corners. On 112 of
  44,000 rounded bodies made for this they do not, by corners that stand out
  by less than 1e-6 mm. All of these still go to the same place, but such a
  corner could move a part by one unit of 1e-5 mm.
- **Marks in the printer's procedures.** Studio's cooling reads the procedures of
  a layer as if it had written them itself. The line `;not reset fan`, which the
  P2S has in its layer change, works as in Studio: the listing leaves the
  auxiliary fan alone on that layer. We refuse the other lines that the cooling
  understands, because the layer does not know them: moves, waits, changes of the
  tool, `M624`, `M625` and Studio's own marks for fans and speeds, such as
  `;_EXTRUDE_END` and `; Slow Down Start`. No layer change of Bambu Lab's presets has
  one of them.
- **Names in the printer's procedures.** Every procedure can use all values that we
  give to templates. Studio stops at a name that it gives only to others, such as
  `current_filament_id` in `before_layer_change_gcode`, and at
  `current_layer_height`, which it does not have.
- **After the executable block.** Studio writes the statistics of the filament there
  and, on printers that filter the air, `complete_print_exhaust_fan_speed`. Our
  listing ends with the block, so nothing sets this speed. The exhaust fan during
  the print, `during_print_exhaust_fan_speed`, is in the block.
- **Places of several parts.** Studio's arranger is ported for one part on a
  rectangular bed that starts at 0, in a print by layers. Missing are round and
  polygonal beds, the smaller bed of a print by objects, with a skirt or with
  supports, `best_object_pos`, and the turning of long parts for a printer that
  moves the bed in Y. More parts go on our own grid. At the same places they
  [print as in Studio](studio-parity.md#several-parts).
- **Numbers of labels.** Studio counts everything that a session creates and
  labels an object with the count. Ours are the numbers that its command line
  gives to the same files, each an object of its own. In a window of Studio they
  depend on what it did before.
- **Stock infill.** Most processes that come with Studio have a grid at 45°.
  We import that pair as lines along the axes, which is what the fixtures have.
  **Infill pattern** and **Infill direction** give Studio's own. Any other
  pattern or direction is imported as it is, such as the gyroids at 45° of the
  High Quality processes.
- **Finer numbers.** Studio computes with whatever a preset says. We keep
  speeds and flows in thousandths, densities and shares of another speed in
  hundredths of a percent, the diameter of the filament and the gap to a raft in
  nanometres, other lengths in micrometres and directions in whole degrees. The diagnostics of a preset
  name each value that is finer than that, and what we use for it.

- **An object without a first layer.** Studio refuses one whose first layer is too
  thin for any path. We slice it, so that **Slices** can show the reason, and
  **Check labels** reports an error.

## What Studio does by accident

The ports keep these, because they decide paths.

- Two reads of freed memory have the values that macOS leaves there: the
  crossings of a floating shell and the support of a tapering line.
- A string of seams leaves out the layer below its start if the way up ends
  before the top.
- Collapsing edges of the visibility mesh never updates triangle 0.
- The seam of an inner wall moves into its corner. If the sides of the corner lie
  on each other, that point is too far away for a coordinate. Studio's program
  then keeps the lower half of the number, and the wall starts at the point
  closest to that.
- Cooling takes the last extruded amount for the length of a line that does
  not move.
- The width of a brim follows the fastest speed of the print. The speed of
  supports counts even if there are none.
- If no line fits in the first layer, only its islands above which the second
  layer has material get a brim. That is so even if the first layer has not
  taken the shape of a later one.
- An object can lose its lowest layers, for example if its mesh has a hole near
  the bed. The first layer that has contours then counts as the first of the
  object. It has the widths, walls, solid bottom and fans of one, high above the
  bed. Only its speeds are those of other layers. Its bottom prints as fast as a
  bridge, because Studio counts on the gap to a raft (`raft_contact_distance`),
  also without a raft.
- The repair of a Voronoi diagram examines the defective one again after
  its first attempt, and so goes on to the second angle.
- On the plate, a lone part is off the centre: by up to one unit, and by more
  if it has sharp corners. What Studio centres is the outline 1 mm around the
  part, with its corners cut off.
- The marks count G1, G2 and G3, but their times also G0 and G28. So every
  mark lags behind by those moves.
- A pause counts for the first move that is still in the queue, although the
  printer waits behind the last one.
- `M221 S`, which saves the flow, reads as a flow of zero. From there on
  nothing limits the speed of the filament.
- An arc of less than 1 µm can end at the coordinates where it starts. For
  the printer that is a whole circle, so the nozzle goes round once, a few
  tenths of a millimetre wide and with next to no filament. Two of about
  1,200 parts have one.

## Stages for a whole object or plate

These read all layers at once, because Studio's algorithm does. An edit of one
layer runs them again. The other ports that make paths run layer by layer. The
order of a layer, its moves and its G-code also read what the layer before it
left: the nozzle, the last path, the filament. They run again only as far as
that differs. Not ports, but whole as well, are the cut of the mesh, which runs
once for an object, and what puts the layers together for the plate: the plan
of all moves, its times and limits, the listing and the checks.

- The heights of the layers. They read only the top of the object.
- The visibility of seams, and their alignment along the object
- The repair of the first layers, and the empty layers at the top and the bottom
- Which layers have bridges over infill that build on each other. The bridges
  themselves run cluster by cluster.
- Brims, and the place of a part on the bed
- The time estimate and its marks

## Not ported

These settings keep our own algorithms for the whole plate: print by object, no
walls, vertical shells other than **Enabled**, no detection of floating shells
or of overhang walls, thick external bridges, a bridge flow or angle of your
own, a **Max infill turn** other than **Auto**, seams away from overhangs, a
slice closing radius of 0 and a wall resolution of 1 µm or less.
`Obstacle::in_settings()` in `crates/slicer/src/native.rs` decides that. The
plan keeps the first object and setting in the way, and **Slices** names them.

The infill pattern and direction, the width of tops and of the first fill, the
slower walls of small loops, and brims then have no effect, and **Monotonic**
tops are rectilinear. Monotonic lines are ours as well. The app says so below
these settings.

Settings that the ports do not cover, such as other seams, keep our own
algorithms for the whole plate.

The settings of presets in this table have no port. The slice goes on without
them, and an imported honeycomb prints as lines. The diagnostics of the preset
then name the key and its value, unless that value changes nothing in Studio
either. `UNPORTED` in `crates/profiles/src/import/decode.rs` has the values that
change nothing.

| Part of Studio | Settings |
|---|---|
| Arachne walls | `wall_generator` |
| Order of walls and infill | `wall_sequence`, `is_infill_first`, `print_sequence` |
| Shape of walls | `alternate_extra_wall`, `precise_outer_wall`, `reduce_crossing_wall`, `fuzzy_skin`, `interface_shells`, `interlocking_beam` |
| Holes and size | `counterbore_hole_bridging`, `enable_circle_compensation`, `xy_hole_compensation`, `xy_contour_compensation`, `filament_shrink` |
| Slices | `slicing_mode`, `spiral_mode`, `precise_z_height` |
| Supports, rafts and skirts | `enable_support`, `raft_layers`, `skirt_loops`, `draft_shield` |
| Brims other than automatic | `brim_type` |
| Scarf seams | `seam_slope_type`, `filament_scarf_seam_type` |
| Patterns other than zig-zag, monotonic for surfaces, monotonic lines for tops, grid and gyroid for sparse infill | `sparse_infill_pattern`, `internal_solid_infill_pattern`, `top_surface_pattern`, `bottom_surface_pattern`, `sub_top_surface_pattern` |
| Widths from the nozzle | a `line_width` of 0, for lines that have no width of their own |
| Lines of infill | `sparse_infill_anchor`, `sparse_infill_anchor_max`, `fill_multiline`, `infill_combination`, `conformal_infill`, `periodic_modifier`, `monotonic_travel_into_wall`, `top_surface_density`, `bottom_surface_density`, an `infill_wall_overlap` in millimetres |
| Ironing | `ironing_type` |
| Flow | `print_flow_ratio`, `initial_layer_flow_ratio`, `top_solid_infill_flow_ratio`, `filament_velocity_adaptation_factor` |
| Speeds | `filament_adaptive_volumetric_speed`, `enable_height_slowdown`, `z_direction_outwall_speed_continuous`, `travel_speed_z`, `role_base_wipe_speed`, `machine_min_extruding_rate`, `machine_min_travel_rate` |
| Speeds of 0 | `initial_layer_speed`, `initial_layer_infill_speed`, `overhang_totally_speed`, `filament_retraction_speed` |
| Cooling | `cooling_slowdown_logic`, `no_slow_down_for_cooling_on_outwalls`, `overhang_threshold_participating_cooling`, `aux_fan_independent_control`, `sync_auxiliary_fan_to_second_fan` |
| Filament after a retraction | `retract_restart_extra`, `filament_retract_restart_extra` |
| Listing | `enable_arc_fitting`, `use_relative_e_distances`, `silent_mode`, `farthest_point_timelapse`, `printer_structure` |

A preset with a speed of 0 for outer walls, sparse infill, solid infill,
vertical shells, bridges or travel is not loaded at all.

These parts of Studio have no port, either:

- Several materials, painted parts and negative volumes
- Seams other than aligned
- Times for the silent mode, for several nozzles, for flavours other than
  Marlin and for `;VG1`, the moves in the filament change of newer printers
  such as the P2S

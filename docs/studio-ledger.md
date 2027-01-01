# Studio port ledger

Ports of Bambu Studio 02.09.02.62 for the
[fixture configuration](studio-parity.md#scope) and for other settings, in
execution order. Layers
are those of 107 fixtures whose result equals Studio's bit by bit, given
the state that Studio had at that point. `crates/studio/examples/parity.rs`
makes the comparison. A link leads to a comparison of whole listings.

| Studio | Ours | Equal layers |
|---|---|---:|
| Clipper 6, `ClipperUtils`, `ShortestPath` | `clipper6` | golden data |
| `TriangleMesh`, admesh | `mesh/src/studio/{admesh,its}.rs` | golden data |
| `layer_height_profile_from_ranges`, `generate_object_layers` | `mesh/src/studio/layers.rs` | 8,533 of 8,533 |
| `slice_mesh`: planes, chaining, loops | `mesh/src/studio/sections.rs` | 8,533 of 8,533 |
| `slice_mesh_ex`, closing, simplification | `studio/slices.rs` | 8,533 of 8,533 |
| The same with a closing radius of 0, or a resolution of 1 µm or less, which keeps every corner | `studio/slices.rs` | [other settings](studio-parity.md#other-settings) |
| `elephant_foot_compensation` | `studio/elephant_foot.rs` | 107 of 107 |
| `fix_slicing_errors`, first layers | `studio/slices.rs` | 8,533 of 8,533 |
| `arrange` for one part, printed by layer or by object, NLopt's `LN_SBPLX` | `studio/arrange.rs` | 107 of 107 |
| `make_brim`, automatic | `studio/brim.rs` | 107 of 107 |
| `PerimeterGenerator::process_classic`, overhangs, gap fill | `studio/{walls,overhang,medial_axis,thick,voronoi}.rs` | 8,533 of 8,533 |
| `process_classic` without walls, or with `detect_overhang_wall` off | `studio/walls.rs`, `slicer/src/native/{walls,route}.rs` | [other settings](studio-parity.md#other-settings) |
| `PerimeterGenerator::overhang_flow` | `studio/walls.rs` | [other settings](studio-parity.md#other-settings) |
| `ArcFitter` | `studio/arcs.rs` | 8,533 of 8,533 |
| Lines in place of arcs, without `enable_arc_fitting` | `studio/arcs.rs`, `slicer/src/native/{walls,fills}.rs` | [other settings](studio-parity.md#other-settings) |
| `detect_surfaces_type`, `prepare_fill_surfaces` | `studio/surfaces.rs` | 8,533 of 8,533 |
| `discover_vertical_shells`, enabled and partial | `studio/surfaces.rs` | 8,533 of 8,533 each |
| `process_external_surfaces`, bridge direction | `studio/{external,expansion,bridge_direction}.rs` | 8,533 of 8,533 |
| The same with a `bridge_angle` | `studio/external.rs` | [other settings](studio-parity.md#other-settings) |
| `LayerRegion::bridging_flow`, `Flow::with_flow_ratio`, `with_cross_section`, `with_spacing` | `studio/flow.rs`, `slicer/src/native.rs` | [other settings](studio-parity.md#other-settings) |
| `discover_horizontal_shells`, for vertical shells that are disabled | `studio/horizontal_shells.rs`, `slicer/src/native/shells.rs` | 8,533 of 8,533 |
| `bridge_over_infill` | `studio/infill_bridges.rs` | 8,533 of 8,533 |
| `discover_sub_top_surfaces` | `studio/surfaces.rs` | 8,533 of 8,533 |
| `group_fills` | `studio/fill/group.rs` | 8,533 of 8,533 |
| `FillRectilinear`, `FillMonotonic`, `FillMonotonicLineWGapFill` | `studio/fill/{scan,rectilinear,monotonic,top}.rs` | all |
| `FillConcentricInternal`, Arachne | `studio/{fill/concentric,arachne}.rs` | all |
| `FillFloatingConcentric`, with and without the detection of floating shells | `studio/fill/floating.rs` | 4,136 of 4,136 each |
| `FillGrid`, `FillGyroid`, `connect_infill`, `EdgeGrid` | `studio/fill/{grid,gyroid,connect}.rs`, `studio/edge_grid.rs` | [other settings](studio-parity.md#other-settings) |
| `SeamPlacer`: visibility, candidates, alignment, placement | `studio/seam.rs` | 8,533 of 8,533 |
| Seams at the back, nearest and random, and away from overhangs | `studio/seam.rs` | [other settings](studio-parity.md#other-settings) |
| `process_layer`, `extrude_loop`, `extrude_infill`: order | `studio/order.rs` | 8,533 of 8,533 |
| `chain_print_object_instances` | `slicer/src/native/route.rs` | [several parts](studio-parity.md#several-parts) |
| `set_object_info`, `get_labeled_id`: `M624`, `M625`, `M639` | `studio/labels.rs`, `studio/motion.rs` | [several parts](studio-parity.md#several-parts) |
| `_do_export`: objects printed one after another, and the reset of `CoolingBuffer` between them | `studio/{motion,cooling}.rs`, `slicer/src/native/{route,motion,pace,fan}.rs` | [several parts](studio-parity.md#several-parts) |
| `sequential_print_clearance_valid`: whether the head, the rods or the lid could hit a finished object, or one is on an excluded area | `studio/clearance.rs`, `slicer/src/validation/clearance.rs` | the same of 1,344 random prints are refused (551), with 12 sets of values, and the same of 52 plates right at the limits |
| `travel_to`, `needs_retraction`, `retract`, `Wipe`, lifts | `studio/motion.rs` | 8,524 of 8,524 |
| `_extrude`: speeds, those of small loops, `smooth_speed_discontinuity_area` | `studio/speed.rs` | 8,524 of 8,524 |
| `path_touches_bed`, for bridges above the first layer | `studio/{extrusion,motion,order,speed}.rs` | [other settings](studio-parity.md#other-settings) |
| `CoolingBuffer` | `studio/cooling.rs` | 8,524 of 8,524 |
| `_do_export`: `m_layer_count` | `slicer/src/procedures/extent.rs` | all |
| `first_layer_projection`, `m_first_layer_convex_hull` | `slicer/src/procedures/extent.rs`, `studio/brim.rs` | all |
| `get_outer_wall_volumetric_speed` | `profiles/src/procedures.rs` | all |
| `GCodeProcessor`: times, `M73` | `studio/estimate.rs` | 107 of 107 |

Paths under `studio/` are in `crates/studio/src`. The three rows before
the last give values to the printer's G-code templates, whose 221,627 lines in
the 107 listings [equal Studio's](studio-parity.md#check-it). The templates of the
fixture configuration do not use `max_print_z`, which is ported as well. The total
of the last row is the time of the print in the app and in the archive.

`discover_horizontal_shells()` goes from surface to surface and spreads each over
the layers near it. Ours goes through the layers once from the bottom for all
bottoms, and once from the top for all tops. A bottom only changes layers above it
and a top those below, so the result is the same. The steps of the infill equal
Studio's on all 8,533 layers with vertical shells disabled, with partial ones and
without the detection of floating shells, too. `VERTICAL_SHELL` and
`DETECT_FLOATING` tell `parity.rs` what the dump has.

`crates/studio/examples/estimate.rs` checks the last row by itself: it takes the
time marks out of Studio's listings, estimates the times and expects the same
file again.

## Differences that remain

- **Floating shells on 19 layers of seven fixtures.** Studio looks for
  crossings in points that it has already freed. In shells of more than 128
  points the result depends on a memory address and changes from run to
  run. Ours is always the same, and equal to `studio-defined`. The installed
  Studio and `studio-oracle` can differ in 20 of the 4,136 fills.
- **Time-lapse.** Studio always writes the printer's hook for it. So do we,
  unless **Time-lapse** is off. On a plate with several parts Studio's labels
  around the hook are always there.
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
- **Procedures of other printers.** Our generic listing does not have them. If one resets
  the filament with `G92 E0` before each layer, Studio's cooling counts a little less way
  there, and layers that it slows down can differ by 1 or 2 mm/min.
- **Beds that do not start at 0**, as those of the Creality CR-6 SE and Max. Studio
  arranges in the coordinates of the machine. A single part lands 0.02 µm from ours there,
  so some points differ by 1 µm. At the same place all coordinates are equal, also those
  of brims, which we make in the coordinates of the machine as well. That was compared on
  beds that start at 0 and at 5 mm.
- **Names in the printer's procedures.** Every procedure can use all values that we
  give to templates. Studio stops at a name that it gives only to others, such as
  `current_filament_id` in `before_layer_change_gcode`, and at
  `current_layer_height`, which it does not have. We stop at `layer_num` and `layer_z`
  in `machine_end_gcode`, which Studio sets there.
- **After the executable block.** Studio writes the statistics of the filament there
  and, on printers that filter the air, `complete_print_exhaust_fan_speed`. Our
  listing ends with the block, so nothing sets this speed. The exhaust fan during
  the print, `during_print_exhaust_fan_speed`, is in the block. Like the other lines
  that Studio writes because of the printer, it comes from
  `crates/slicer/src/gcode/frame.rs`.
- **First layer time.** `first_layer_time` in the archive comes from our motion
  after the slowdown, and not from the estimate of the listing.
- **Places of several parts.** Studio's arranger is ported for one part on a
  rectangular bed that starts at 0, printed by layer or by object. Missing are round
  and polygonal beds, the smaller bed with a skirt or with supports,
  `best_object_pos`, and the turning of long parts for a printer that
  moves the bed in Y. More parts go on our own grid. At the same places they
  [print as in Studio](studio-parity.md#several-parts).
- **Place of a flat part printed by object.** The part keeps half the reach of the
  head (`extruder_clearance_max_radius`) around it, as with Studio's command line.
  Studio's window takes only 4 mm for a part lower than `nozzle_height`. We do not.
- **Distance between objects printed one by one.** Studio refuses to slice objects
  whose hulls come closer than the reach of the head, and high ones by the rows that
  they stand in. If all are lower than the nozzle, 4 mm are enough for it. We slice
  them, and **Validation** blocks the file. The check is Studio's rule. Every object of
  ours counts as one of its own, while Studio takes copies of one model as a single
  object and does not check copies alone. We print no skirt, for which Studio keeps more
  room. A way to the next object that goes through a finished one gets a note. Studio
  does not look for that.
- **Excluded areas.** Printed by layer, or with a single object, Studio refuses an
  object whose convex outline is on an excluded area. We only look at the paths. Ours
  also counts travel and lifts there, and blocks a few plates that Studio prints.
- **Random seams on another machine.** Studio takes a random seam from the sine of
  the wall's first position, times 43,758. So the last bit of the sine moves the seam,
  and the C libraries of macOS and Linux differ there in about one of six cases. We use
  the sine of the machine, as Studio does. A listing with random seams can only be
  compared with one made on the same system.
- **Spiral lifts.** Studio keeps them inside the area of the nozzle that prints, ours
  stay inside the whole bed. Next to the edge of such an area a lift can turn the
  other way.
- **Numbers of labels.** Studio counts everything that a session creates and
  labels an object with the count. Ours are the numbers that its command line
  gives to the same files, each an object of its own. In a window of Studio they
  depend on what it did before.
- **Finer numbers.** Studio computes with whatever a preset says. We keep
  speeds and flows in thousandths, densities and shares of another speed in
  hundredths of a percent, the diameter of the filament and the gap to a raft in
  nanometres, other lengths in micrometres and directions in whole degrees. The diagnostics of a preset
  name each value that is finer than that, and what we use for it. A preset with an
  infill direction or a bridge angle above 360° is refused. Studio takes any.
- **An object without a first layer.** Studio refuses one whose first layer has no
  path, because it is too thin for any, or because there are no walls, no bottom layers
  and no infill. We slice it, so that **Slices** can show the reason, and
  **Check labels** reports an error. Only if no layer of an object has a closed outline,
  there is no print of the plate, as in Studio. The message says whether the surface of the
  object is open or the object too thin.

## What Studio does by accident

The ports keep these, because they decide paths.

- Two reads of freed memory have the values that macOS leaves there: the
  crossings of a floating shell and the support of a tapering line.
- A string of seams leaves out the layer below its start if the way up ends
  before the top.
- Collapsing edges of the visibility mesh never updates triangle 0.
- The switch that keeps seams away from overhangs is hidden for the nearest seams, but
  Studio still reads it for them.
- Random seams are not random. The same wall at the same place always starts at the
  same point.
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
- A thin bridge that a low bridge flow would make narrower than its layer is high
  becomes a round line. Studio takes the radius of its section for the width, so it
  gets a quarter of the material. For lines of 0.42 mm on layers of 0.2 mm that
  is below a flow of about 0.42.
- A bridge flow that changes the section of a line by less than 0.0001 mm² changes
  nothing, such as 1.001. Thick bridges follow every step.
- A thick bridge is as high as the nozzle is wide, so on thin layers it can touch the
  bed from the second layer. Studio then prints it with the speed and acceleration of
  the first layer, and walls next to it speed up from there.
- With thick bridges, areas over infill and over air are filled as one if they have the
  same direction. **Slices** then shows all of them as bridges over air.
- Without a lift, the way to the next object of a print by object sinks to the height of
  the object that it leaves, also over a higher one that is finished. **Validation**
  has a note for that, which blocks nothing.
- Between two objects of such a print, filament is pulled back outside the label of
  either. So leaving out an object that failed can cause one more retraction.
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
- An arc that runs counterclockwise is not found if its middle point lies exactly to the
  right of its centre. Clockwise it is.
- The direction of a bridge over sparse infill is a vote along the outline of its area, in
  which the edge from the last point back to the first has no part. So it can depend on the
  point where the outline starts.
- On a top surface the short way between two lines counts as printed, although it has no
  filament. So Studio does not fill a gap below such a way.

## Stages for a whole object or plate

These read all layers at once, because Studio's algorithm does. An edit of one
layer runs them again. The other ports that make paths run layer by layer. The
order of a layer, its moves and its G-code also read what the layer before it
left: the nozzle, the last path, the filament. They run again only as far as
that differs. Not ports, but whole as well, are the cut of the mesh, which runs
once for an object, and what puts the layers together for the plate: the plan
of all moves, its times and largest flows, the listing with the counts of its labels
and what its arcs stand for in the plan, and the checks.

- The heights of the layers. They read only the top of the object.
- The visibility of seams, for aligned and nearest ones, and the alignment along the
  object, for aligned ones and those at the back. Random seams run layer by layer. The
  nearest are chosen in the order of the print.
- Solid layers near surfaces, for vertical shells that are disabled. They go
  up through the layers of the object and down again, layer by layer.
- The repair of the first layers, and the empty layers at the top and the bottom
- Which layers have bridges over infill that build on each other. The bridges
  themselves run cluster by cluster.
- Brims, and the place of a part on the bed
- The time estimate and its marks

## Not ported

The settings of presets in this table have no port. The slice goes on without
them, and an imported honeycomb prints as lines. The diagnostics of the preset
then name the key and its value, unless that value changes nothing in Studio
either. `UNPORTED` in `crates/profiles/src/import/decode.rs` has the values that
change nothing. The X1C export refuses a preset with such a diagnostic.

| Part of Studio | Settings |
|---|---|
| Arachne walls | `wall_generator` |
| Order of walls and infill | `wall_sequence`, `is_infill_first` |
| Shape of walls | `alternate_extra_wall`, `precise_outer_wall`, `reduce_crossing_wall`, `fuzzy_skin`, `interface_shells`, `interlocking_beam`, and a `fuzzy_skin_thickness` or `fuzzy_skin_point_distance` of 0, with which Studio simplifies all walls more |
| Holes and size | `counterbore_hole_bridging`, `enable_circle_compensation`, `xy_hole_compensation`, `xy_contour_compensation`, `filament_shrink` |
| Slices | `slicing_mode`, `spiral_mode`, `precise_z_height` |
| Supports, rafts and skirts | `enable_support`, `enforce_support_layers`, `raft_layers`, `skirt_loops`, `draft_shield` |
| Brims other than automatic | `brim_type` |
| Search for clumps at the nozzle, and its area without brims | `enable_wrapping_detection` |
| Scarf seams | `seam_slope_type`, `filament_scarf_seam_type` |
| Patterns other than zig-zag, monotonic for tops, bottoms and the layer below tops, monotonic lines for tops, and grid and gyroid for sparse infill. Solid infill inside the part has only zig-zag | `sparse_infill_pattern`, `internal_solid_infill_pattern`, `top_surface_pattern`, `bottom_surface_pattern`, `sub_top_surface_pattern` |
| Widths from the nozzle | a `line_width` of 0, for lines that have no width of their own |
| Lines of infill | `sparse_infill_anchor`, `sparse_infill_anchor_max`, `fill_multiline`, `infill_combination`, `conformal_infill`, `periodic_modifier`, `monotonic_travel_into_wall`, `top_surface_density`, `bottom_surface_density`, an `infill_wall_overlap` in millimetres |
| Ironing | `ironing_type` |
| Flow | `print_flow_ratio`, `initial_layer_flow_ratio`, `top_solid_infill_flow_ratio`, `filament_velocity_adaptation_factor` |
| Unlimited flow | a `filament_max_volumetric_speed` of 0, for which we take 12 mm³/s |
| Speeds | `filament_adaptive_volumetric_speed`, `enable_height_slowdown`, `z_direction_outwall_speed_continuous`, `travel_speed_z`, `role_base_wipe_speed`, `machine_min_extruding_rate`, `machine_min_travel_rate` |
| Speeds of 0 | `initial_layer_speed`, `initial_layer_infill_speed`, `overhang_totally_speed`, `filament_retraction_speed` |
| Cooling | `cooling_slowdown_logic`, `no_slow_down_for_cooling_on_outwalls`, `overhang_threshold_participating_cooling`, `aux_fan_independent_control`, `sync_auxiliary_fan_to_second_fan` |
| Temperature of the nozzle, without a template that sets it | `ooze_prevention` |
| Temperature of the chamber | `support_chamber_temp_control` |
| Retractions of the firmware, filament after a retraction | `use_firmware_retraction`, `retract_restart_extra`, `filament_retract_restart_extra` |
| The printer's lines between two objects | `printing_by_object_gcode` |
| Times of the estimate | `default_ams_type`, `default_nozzle_volume_type` |
| Listing | another `gcode_flavor` than Marlin for a printer of Bambu Lab, `gcode_add_line_number`, `post_process`, `use_relative_e_distances`, `silent_mode`, `timelapse_type`, `farthest_point_timelapse`, `printer_structure` |
| What Studio reads only for printers of others | `accel_to_decel_enable`, `default_jerk`, `enable_pressure_advance`, `exclude_object` |
| What only OrcaSlicer has | `bridge_density`, `extra_perimeters_on_overhangs`, `hole_to_polyhole`, `internal_bridge_density`, `internal_bridge_flow`, `overhang_reverse`, `staggered_inner_seams`, `wall_direction` |

Studio has no seam at the front. A preset that asks for one gets aligned seams, and one with
a `seam_position` that we do not know a seam at the back. The diagnostics name both.

A preset with a speed of 0 for outer walls, sparse infill, solid infill,
vertical shells, bridges or travel is not loaded at all, nor is a printer with a
`retraction_speed` of 0.

These parts of Studio have no port, either:

- Several materials, painted parts and seams, and negative volumes
- Objects that somebody sinks into the bed in Studio's window. Ours always stand on it, as
  after an import
- Times for the silent mode, for several nozzles, for flavours other than
  Marlin and for `;VG1`, the moves in the filament change of newer printers
  such as the P2S

## Ours alone

Studio has no counterpart for these. None of them changes how the ports make a path.

- **Bed width, Bed depth and Build height.** Studio only has them in the preset of a
  printer. A job of ours starts with those of its printer and can have others, so that a
  machine without a preset can be used, too. The checks take them as limits. Brims,
  spiral lifts and the place of a part go by the bed, as in Studio.
- **Junction deviation.** Our motion has one for corners, where Studio's estimate has
  the jerk of each axis. It decides the times of the generic listing and the average
  speeds in the app. The time of a print on the X1 Carbon is Studio's estimate.
- **Firmware, Startup prime and Park lift.** They belong to the generic listing, for
  Marlin or Klipper, which we write for all printers but the X1 Carbon. Nobody has
  reviewed the procedures of the others here, so it homes, heats, primes and parks with
  lines of its own. A file for the X1 Carbon uses neither the prime nor the lift.
- **Time-lapse** off leaves out the printer's hook, which Studio always writes. The
  printer skips it anyway unless it records.
- **The built-in printers, materials and processes.** With them the app works without
  Studio's presets. Their prints have the same ports.
- **The checks before an export.** Studio writes files that
  [these](studio-parity.md#safety-checks) block. They change no path.

The comparison with Studio leaves these options out. `OWN` in
`crates/plate-archive/examples/studio_parity/settings.rs` names them, and the few others
that change nothing in Studio's listing without a raft or supports.

# AcornSlicer

AcornSlicer is an experimental 3D-printing slicer written in Rust. It
reuses work down to individual objects and layers. The desktop app uses
[GPUI](https://gpui.rs) 0.3 and a wgpu (Metal) plate viewport.

**AcornSlicer generates G-code that a Bambu Lab X1 Carbon (X1C) can execute.**
In [physical tests](docs/benchy-x1c.md#x1c-progress-reporting), an X1C
printed a test block and all 240 layers of 3DBenchy. The printer reported
`FINISH` at 100% for the Benchy. Those runs used earlier revisions.
[Local X1 Carbon export](#local-x1-carbon-g-code-export) currently supports
one checked PLA Basic configuration.

[![Sliced 3DBenchy beside the complete pipeline in the Slices panel](docs/screenshot.jpg)](docs/screenshot.jpg?raw=1)

*3DBenchy at layer 240 of 240, sliced with our
[older algorithms](#which-algorithms-make-the-paths). Changing infill from
15% to 30% reused the walls on all 240 layers. Green marks cached stages
and orange marks stages that ran again. A print with Bambu Studio's
algorithms has other stages.
[View all 47 nodes at full resolution](docs/screenshot.jpg?raw=1).*

## Project goals

- **Same inputs, same toolpaths.** Give randomized steps explicit seeds
  and resolve ties consistently. For a fixed plate, settings and seeds,
  a fresh slice, a cached slice and an edit followed by undo should agree
  regardless of thread count. See [what holds today](#what-holds-today).
- **Port proven slicing algorithms.** Adapt selected algorithms from
  Bambu Studio, PrusaSlicer and OrcaSlicer to a deterministic directed
  acyclic graph (DAG) of strongly typed Rust stages. Give each stage
  explicit inputs and keep geometry, routing, machine policy and G-code
  generation separate. The [Bambu Studio ports](docs/studio-parity.md)
  write the same program for the printer as Studio, byte for byte: for 107
  test parts, and for 1,033 of the 1,038 settings that
  we compare. Our checks refuse the other five.
- **Make every edit explainable.** Recompute only the affected objects,
  layers and stages. Show the dependencies, settings and intermediate
  geometry in **Slices** so you can see what changed and what was reused.
- **Check the generated paths.** Compare the listings with Bambu Studio's,
  byte for byte, [on GitHub](docs/studio-parity.md#in-ci) for each pull request
  and each push to `master`. Before an export,
  [replay the listing](#g-code-replay-and-checks) and check its flow, travel,
  retractions and labels, and whether the paths have something below them.

## Determinism

Move one of two parts across the plate. The best route between them
may change, but each part still has the same walls and infill. AcornSlicer
can reuse those paths and choose the route again. The result should
agree with slicing the edited plate from scratch.

The name reflects a goal for future tree supports. With the same inputs
and seed, you should get the same tree.

### How it works

Slicing is a graph of typed stages in [`crates/pipeline`](crates/pipeline/src/lib.rs).
A stage's cache key is a BLAKE3 hash of its Rust type, algorithm version,
effective settings and input fingerprint. Each output gets its own content
fingerprint. If a stage runs again and returns identical content, that
input to the next stage is unchanged. The next stage can reuse its result
if its other inputs still match and the result is still cached.

The slicer cuts each mesh in a batch, then tracks individual sections.
Some stages read neighbouring layers or carry state forward. Independent
objects and layers can run in parallel on the Rayon pool. Concurrent
requests for the same key share work in progress. A thread that others wait
for does not wait for the pool itself, so they cannot block each other.
[Reuse and preview budgets](#reuse-and-preview-budgets) and
[Layer evaluation](#layer-evaluation) cover the details.

### What holds today

These tests check specific edits with a warm cache. The H2C cases require
the installed Bambu Studio profiles for both printers. Those of
`crates/slicer` are about our [older algorithms](#which-algorithms-make-the-paths).

| Edit | What the test verifies | Test |
|---|---|---|
| Move one object in XY | Route selection runs again. Both objects reuse walls, connected infill, local ordering and route candidates. | [`routes.rs`](crates/slicer/tests/routes.rs) |
| Change only the dialect to Klipper | Only the G-code listing runs again. | [`jobs.rs`](crates/profiles/tests/jobs.rs) |
| Switch the active H2C tool | Only the brims and validation run again. The brims stay the same unless the area of the tool cuts them, so no path is planned again. With **Shorter travel** only validation runs. | [`jobs.rs`](crates/profiles/tests/jobs.rs) |
| Switch from X1 Carbon to H2C, then to PETG | Both edits preserve the placed deposits. The printer change reruns validation. Restoring the original X1 Carbon job recomputes nothing. | [`jobs.rs`](crates/profiles/tests/jobs.rs) |
| Change wall resolution from 0 to 12 µm, then undo | Wall simplification runs again. Raw perimeters, skin and infill stay cached. Undo restores the original G-code fingerprint with no recomputation. | [`resolution.rs`](crates/slicer/tests/resolution.rs) |
| Add islands on one layer with skins off and the infill origin fixed | The mesh is cut again. Only the edited layer recomputes regions, perimeters and infill. Plate and print fingerprints match a cold slice. | [`flow.rs`](crates/slicer/tests/flow.rs) |
| Change the first layer height of a block | All ten XY sections keep their local paths. The new Z heights change the plate and print fingerprints. | [`flow.rs`](crates/slicer/tests/flow.rs) |
| Repeat a section or duplicate a part | A 500-layer tower with skins off computes one wall set and two infill directions. A duplicate reuses aligned seams and wall starts. | [`flow.rs`](crates/slicer/tests/flow.rs), [`aligned_seams.rs`](crates/slicer/tests/aligned_seams.rs) |

With the **Studio** path order, and where it says so with **Shorter travel**,
[`architecture.rs`](crates/slicer/tests/studio/architecture.rs)
compares the key and the output of every stage, and the G-code. It uses small
parts and the settings of an X1 Carbon.

| Case | What the test verifies |
|---|---|
| Slice with 1, 3 and 8 threads, also with **Shorter travel** | Every stage and the G-code are the same. |
| Edit one of 14 settings: speeds, size of small loops, density, pattern and direction of the infill, acceleration, flow limit, layer time, retraction, wipe or seam gap | The result equals a cold slice. Undo recomputes nothing. |
| The same edits | No stage gives the same output again because of a setting that it does not read. |
| Edit one of 10 settings with **Shorter travel** | The result equals a cold slice. Undo recomputes nothing. Stages declare what they read. |
| Change one of 13 other settings, among them narrow solid infill, thin walls, retraction on layer change, reduced infill retraction, loop direction, wipes, hops, shells and the path order. The first five also with **Shorter travel** | The result equals a cold slice. Undo recomputes nothing. |
| The listing with the printer's start, layer and end procedures: 14 edits, the same 13 changes, and a print without the time-lapse procedure | The result equals a cold slice. Undo recomputes nothing. Without the time-lapse the G-code of the layers is not written again. |
| Edit each number among the settings once, except **Max infill turn**, for which this order has one choice. Start from many configurations, such as no walls, thick bridges, other seams, and two objects printed one after the other | The result equals a cold slice. Stages only run if they declare the setting, or if something before them changed. |
| Change each setting that is no number once, such as vertical shells, arcs, the print sequence or the fan for overhangs | The same. |
| Change the density or the width of sparse infill | Fills of a solid layer stay cached. |
| Move one of two parts | None of Studio's algorithms that make the paths of a part run again. The result equals a cold slice. By object, the part that is printed first also keeps its place in the print. |
| Print a single object by object in place of by layer | The same print. Only the schedule runs again. |
| Add a box to the side of a part, or one more layer | Studio's stages more than 8 layers away stay cached, except those for seams, which look at the whole mesh. |

The [`--architecture`](docs/studio-parity.md#check-the-graph) mode of the
parity tool makes these checks on the parts of the parity corpus. It also
edits a mesh, compares the result with that of a fresh process and undoes an
edit with the cache of the app. GitHub runs it for five public parts, and the
undo for all 53.

Seam visibility sampling and monotonic region ordering use fixed seeds
with a Rust port of [`std::mt19937_64`](crates/slicer/src/mt19937.rs).
G-code templates that call `random` use a separate
[seeded generator](crates/gcode-template/tests/evaluation.rs).

### Not claimed yet

| Claim | Status |
|---|---|
| Same output with any thread count, for all settings | Checked only with the X1 Carbon's settings, for the path orders **Studio** and **Shorter travel**. |
| Same output in a fresh process | The parity tool checks it with the **Studio** path order, on GitHub for five public parts. `cargo test` does not: its cold slices use a new slicer in the same process. |
| Undo that never recomputes | Only while the results fit the [cache](#reuse-and-preview-budgets). The parity tool checks it with the default of 384 MiB, on GitHub for all public parts. Three of the 107 parts of the corpus need more: `held-out-torture`, `reserve-cap` and `development-gear`. |
| Same output on every platform | Not promised. The sine comes from the C library of the system, as in Bambu Studio. The tests compare small parts with the same recorded listings on Linux and macOS. Larger ones can differ in a last digit: 5 of the 107 listings recorded on a Mac do on Linux. |
| Cache that survives restarts | The cache is process-local. Fingerprints use Rust's `Hash` encoding, which has no stable on-disk format. |
| Seeded tree supports and raft | Not implemented. Brims are automatic only, with the **Studio** path order. |

### Next

- **Wider determinism tests.** Compare fresh processes with **Shorter
  travel**, too, and all stages with other printers and on more than one
  platform.
- **Seeded tree supports.** Give supports their own cached branch so an
  unrelated infill, seam or dialect edit can reuse the tree. Derive
  random choices from a project seed and stable identifiers. Let users
  change the seed to try a variation or save it to reproduce a tree.

## License

This workspace is licensed under the [GNU Affero General Public License,
version 3](LICENSE). The sparse rectilinear infill implementation is a Rust
port of [Bambu Studio 02.09.02.62](https://github.com/bambulab/BambuStudio/tree/v02.09.02.62/src/libslic3r/Fill),
derived from PrusaSlicer by Prusa Research and Slic3r by Alessandro Ranellucci
and contributors. See the [port notes](crates/slicer/src/connect.rs).
The [infill retraction checks](crates/slicer/src/retraction.rs) also adapt
[Studio's perimeter checks](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode/RetractWhenCrossingPerimeters.cpp).
The [Classic wall stages](crates/slicer/src/classic.rs) adapt Studio's
[perimeter generator](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PerimeterGenerator.cpp),
[medial axis](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Geometry/MedialAxis.cpp)
and [variable-width extrusion](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/VariableWidth.cpp).
The [narrow solid generator](crates/slicer/src/solid/bands.rs) adapts
[Studio's Arachne implementation](https://github.com/bambulab/BambuStudio/tree/v02.09.02.62/src/libslic3r/Arachne)
from Bambu Lab, Prusa Research, Ultimaker and contributors. This applies
to internal fill even when the perimeter generator is Classic.

[`crates/studio`](crates/studio/src/lib.rs), [`crates/clipper6`](crates/clipper6/src/lib.rs)
and [`crates/mesh/src/studio`](crates/mesh/src/studio/mod.rs) are ports of
Bambu Studio 02.09.02.62 and of the libraries it is built with: Clipper by
Angus Johnson, Boost.Polygon, ADMesh, Arachne by Ultimaker, libnest2d, NLopt,
Eigen and LLVM's libc++. Each file names its source.
[LICENSES](LICENSES/README.md) has the copyright notices and the texts of their
licences.

## Crates

| crate | what | deps |
|---|---|---|
| `crates/mesh` | binary + ASCII STL parser, `Aabb`, `Plate` scene (drop to z=0, grid arrange, ray pick), planar slicer (`slice_plate`) | studio (wasm-friendly) |
| `crates/clipper6` | Bambu Studio's polygon kernel: Clipper 6, `ClipperUtils` and geometry types | none |
| `crates/studio` | Bambu Studio's slicing algorithms on its own integer grid | clipper6 |
| `crates/pipeline` | Typed computation graph, content fingerprints, shared work and execution traces | blake3, rayon |
| `crates/slicer` | FDM stages, per-object options, integer polygon operations, print planning, G-code and procedure previews | mesh, pipeline, clipper6, studio, clipper2-rust, boostvoronoi, gcode-template, gcode |
| `crates/profiles` | Local printer, tool, process, material and firmware presets, inheritance, provenance, compatibility and template inputs | mesh, slicer, studio, serde_json, gcode-template |
| `crates/plate-archive` | Offline X1C sliced-plate inspection, thumbnails and checked local writer | mesh, slicer, profiles, pipeline, zip, png, serde_json, md-5, sha2, tempfile |
| `crates/gcode` | Typed line parser, modal machine state and motion replay | none |
| `crates/gcode-template` | Standalone Bambu-style template compiler, dependency projection, text expansion and tracing | memchr, rand, regex, regex-syntax |
| `crates/viewport` | Z-up camera, lit meshes, bed, path preview and stage inspection with 4× MSAA | wgpu, glam, mesh, slicer |
| `crates/app` | GPUI binary `slicer` with Prepare and Preview tabs, settings, Slices inspector, layer slider and local export | gpui, gpui_platform, mesh, plate-archive, profiles, slicer, viewport |

## Try the slicing pipeline

1. Load a solid STL and choose **Slice plate**. **Process → Global → Strength**
   starts at **2 wall loops**, **3 top layers**, **3 bottom layers**,
   **15% sparse infill** and **Auto** for **Max infill turn**. A limit for
   the turns in mm, or zero for separate strokes, gives the whole plate to
   our [older algorithms](#which-algorithms-make-the-paths), also if only one
   object has it. Scroll below zero to restore Auto.
   Click a field to type, or
   scroll over it to step. **Quality** controls first and regular layer heights
   (0.04–0.60 mm, both initially 0.20 mm) and extrusion widths. Setting the
   first width to zero uses the individual role widths on every layer.
2. In **Process → Objects**, click **Copy**. Change only the copy’s infill to
   30%. On a typical solid with room for infill, **Slices → Pipeline** shows
   new **Fills** for the copy, followed by the order, the travel, the speeds and
   the G-code of the plate. Switch branches with the buttons beside the object name.
   **Reset** restores the global field and can reuse the original plan.
3. Click a node to isolate its geometry on one layer. The inspector shows its
   settings, geometry count, input and output fingerprints, computation key
   and what changed since the previous preview at that layer index. Compare
   **Surface types**, **External surfaces** and **Fill groups** to see how
   Bambu Studio's algorithms divide a layer, and **Fills** for the lines in it.
   Step through a block to see the top
   and bottom areas give way to sparse infill in the middle.
   To see the older algorithms, set **Planning → Path order** to **Shorter
   travel**. Then compare
   **15% infill** (the clipped strokes at default density) with **Connect
   infill** to see how strokes become continuous extrusion chains. Inspect
   **Sparse walk** for the proposed turns and **Fit sparse paths** for the
   printable chains, including the number of turns rejected by the clearance
   checks. Select a skin mask to see which neighbouring layers it reads. Click
   **Show plate** to see walls (orange), top skin (green), bottom skin
   (purple), sparse infill (blue), internal bridges (yellow) and
   open-air bridges (orange-red) through the
   selected layer. Use the slider, ↑/↓, Shift for ten layers, or Home/End.
   Press `1` for Prepare and `2` for Preview.
4. On a stepped object, change only **Top layers**. **Vertical shells** run
   again, and the solid areas reach farther down from each ledge. The walls
   stay cached.
   Set both skin counts to zero for a part of walls and sparse infill only.
5. In **Process → Global → Planning**, switch from **By layer** to **By object**.
   On a two-object plate with multiple layers, **Schedule**, **Print order**,
   **Travel** and affected downstream stages run. The paths of each object stay
   cached. The cards of **Print order**, **Travel moves**, **Path speeds**,
   **Layer G-code** and **Part fan** then compare the layers of each object with
   the preview before, and give the print sequence as the reason. With a single
   object only **Schedule** runs, as Bambu Studio prints it by layer either way.
   Select **Schedule** to see the previous,
   current and next visits for the selected object and layer. Watch for
   clearance warnings in **Slices**. Use **Show move** to inspect the first
   affected segment. Mesh-only warnings link to **Show object** instead.
   Sequential clearance checks are approximate and cannot certify a safe print.
6. Select **Moves** at the bottom of Preview. Drag the horizontal slider or
   press ←/→ to step through the plan. Shift steps ten moves and Home/End
   jump to the first or last. The current move is yellow. Toggle **Travel**
   to show or hide pink connectors. Use **Layers** or ↑/↓ to return to
   the layer view.
7. In **Process → Global → Speed**, lower **Max volumetric flow** to 3 mm³/s.
   With default layer heights, the wall and infill moves slow down. Look for
   **Path speeds**, **Layer G-code**, **Kinematics**, **Layer times**, **Timing**,
   **Estimate**, **Commands**, **Print job** and **G-code** to run while the walls
   and fills of each object stay cached.
   Compare **Req. speed** with **Avg. speed**. Both use a scale from zero
   to the highest requested speed on the plate. **Avg. flow** shows the
   volume per move divided by its duration, scaled to the peak instantaneous
   flow. **Extrusion** shows millimetres of filament fed per move. The scales
   stay fixed while stepping through layers or moves.
8. Change only the filament diameter from 1.75 mm to 2.85 mm. On a warm
   plate, **Layer G-code**, **Filament**, **Estimate** and **G-code** run for the
   new diameter. **Travel moves** and **Extrusion** stay cached. Check that the
   filament length drops while the deposited volume stays the same. In an X1
   Carbon print the time comes from the finished listing, so **Listing** and
   **Print time** run again as well.
   Compare the mapping fingerprint in **Filament** and **G-code**. Changing
   back to 1.75 mm can reuse all the previous results. **Moves** keeps
   the same selected move when the geometric plan is unchanged. The readout
   shows any retract or prime immediately before that move, requested and
   limited speeds, average speed and flow, filament length, volume and
   duration. The Slices panel shows entry, peak and exit speeds.
9. In **Printer**, try the **Standard** and **Compact** presets or expand
   **Motion and clearance**. Lower X acceleration and inspect **Motion limits**
   and **Kinematics**. On a sequential plate, changing just the toolhead
   radius reruns **Validation** alone. Returning to a previous profile can
   reuse all of its cached results.
10. Open **Slices → G-code**. Select a motion line to highlight its segment
    in yellow. Retract and prime lines select the move immediately following
    them. Drag the move slider or use ←/→ to follow the motion in the listing.
    Switch from **Plain** to **Annotated**, then return to **Slices**.
    The first change reruns **G-code** and downstream inspection. Click a blue
    machine command or use **‹ Event** and **Event ›** to step through
    startup, target changes, cooling waits and shutdown.
11. In **Process → Global → Job**, change the initial nozzle temperature.
    With a warm cache, **Thermal**, **Print job** and **G-code** run. Change
    the initial fan speed to see **Part fan** and **Cooling** run in place of
    **Thermal**.
    Switching between **Marlin** and **Klipper** reuses the same print job.
    **Profile** restores the selected printer’s dialect and enables vendor
    procedures on a single-tool Bambu Lab X1 Carbon.
12. On a small cube, set **Minimum layer time** to 30 s. Inspect **Layer times**,
    then check the fan, temperature and cooling wait in **Slices**. **Part fan**
    shows the fan of each layer. It follows the layer time after the slowdown.
    With **Shorter travel**, **Slowdown** has a card of its own, **Layer times**
    compares the nominal and final duration, and the fan follows the time
    before the slowdown. Switch between
    **By layer** and **By object** on a plate with two cubes to see which
    paths share a cooling interval. **Do not send the preview to a printer.**

The Slices graph follows the typed port dependencies. It expands one object
at a time and groups other branches where scheduling, route selection and
assembly combine objects. Dashed lines carry scan direction. **Ran** (amber) counts computations, **Joined**
(blue) counts requests sharing work in progress, and **Cached** (green)
counts ready results. Each card covers the entire request, with amber taking
priority when some layers ran. Click a node to see the selected layer’s
action. **Output** cards inherit their producer’s color. They add no stage
executions. Inspecting the graph and scrubbing both previews reuse the report.
The slicer records the settings that a stage reads beside the ports that
consume them: numbers as `OptionKey`, others as `Switch`, and the bead shape.
`Plan::setting_inputs(node, layer)` exposes
these to the inspector and headless callers, including first-layer width
and height choices. Profile names and setting origins stay outside cache keys.
If objects are printed one by one, each is compared with itself, also after
another one was removed or hidden.

## Printer and process profiles

**Printer** has selectors for model, nozzle configuration, active tool on
multi-tool models, filament and process. Click a selector and type to filter.
Enter selects the first match and Escape closes the list. The built-in
Standard and Compact machines each have 0.4 mm and 0.6 mm configurations,
with PLA and PETG available offline. The initial job uses Standard, 0.4 mm,
PLA and a 0.20 mm process.

The built-in processes use [Bambu Studio's algorithms](#which-algorithms-make-the-paths).
Their layers, widths, shells, infill and speeds are ours. Everything else is
what Studio takes for a setting that a preset leaves open: Classic walls with a
single one on top surfaces, solid shells where walls slope, bridges with their
detection, aligned seams with a gap of 15% of the nozzle, a slice closing radius
of 0.049 mm, a resolution of 0.01 mm, automatic brims, and curves as lines.

The app reads local, unpacked JSON bundles on a background worker at startup.
On macOS it looks in `Contents/Resources/profiles` under BambuStudio.app
and OrcaSlicer.app in /Applications. Set `SLICER_PROFILE_PATH` to replace
the search paths with a manifest or directories of manifests, separated
by the platform path separator. For example, a `Vendor.json` manifest
references files below its sibling `Vendor/` directory.

```sh
SLICER_PROFILE_PATH=/path/to/profiles/BBL.json cargo run -p app
```

The importer follows each manifest's machine, filament and process lists.
Hidden bases and includes participate in resolution. A local field wins over
an included field, which wins over the inherited base. Cycles, missing
references and malformed values are reported per preset. **Profile details**
shows the bundle version, procedure names, unsupported keys and
diagnostics. A diagnostic names each value that Studio would print with and
we do not: a number finer than ours together with the one that we use, and a
setting [without a port](docs/studio-ledger.md#not-ported). The comparison
with Studio [fails](docs/studio-parity.md#check-it) for a setting that the
importer neither reads nor names, unless there is a reason why Studio prints the
same. The registry lives in memory. The app never writes to the vendor installation or fetches updates.
Binary Orca archives and Prusa INI bundles are outside this importer.

The processes of all vendors use Studio's algorithms. A setting that a process
leaves open has Studio's default, except line widths, which follow `line_width`,
or are 0.45 mm without it. If the default has no port, such as Arachne walls, the
diagnostics name it, too. OrcaSlicer's names and old ones are read as well. That
includes two switches that Studio ignores, `only_one_wall_top` and
`reduce_infill_retraction`, if they are off. For vendors other than Bambu Lab,
layer times may have fractions and `seam_gap` may be in millimetres.

A printer change keeps compatible choices, tries the same preset family, then
uses the printer defaults or another listed compatible preset. Configurations
without a compatible process or material leave the active job intact. An
explicit job edit survives switches. **Reset** returns one field to the
current preset. **Reset profile edits** clears global edits and leaves
per-object overrides intact. Inspect a graph node to see
the defining preset, job edit or object override for its inputs.

Changing printers or bed dimensions preserves all object transforms. The
sidebar checks object bounds and offers **Arrange on bed** when an object
may no longer fit. The grid arrangement centres objects without solving
polygon constraints. Green outlines show nonrectangular printable boundaries,
red marks exclusions and amber marks active tool reach. **Validation**
checks the full path segment and deposited width against the polygons and
checks the active tool's height. These are preview diagnostics.

Try the 0.4 mm X1 Carbon and H2C configurations with the equivalent 0.20 mm
Standard process on a small plate. When effective geometry and ordering
match, both use the same print paths. Different motion limits, retraction,
flow and reach affect their own downstream stages. Selecting another material
can change the multiplier, flow limit, retraction, thermal targets or cooling
policy. The adapter reads initial and regular nozzle and build plate temperatures,
initial fan layers, fan limits, fan threshold, minimum layer time and minimum
print speed. A preset without layer slowdown turns **Slow short layers** off.
Its minimum layer time still decides which layers get the fastest fan.
Returning to an earlier selection can reuse its cached evaluation.

**Printer → Build plate** lists surfaces with positive temperature targets
for the active filament. The two temperatures in the picker apply to the
first layer and subsequent layers. **Profile default** honors an imported
plate selection. Otherwise the preview prefers **Textured PEI Plate** and
falls back to **High Temp Plate** when only the latter has targets.
Select the surface fitted to your printer. Explicit Job temperature edits
still take precedence. Switching surfaces updates the corresponding thermal
targets and template inputs while retaining the geometric toolpaths.

### Rust API

`profiles::Registry` stores typed presets. A `profiles::Job` selects a
printer configuration, a process, one material per physical tool, the active
tool and explicit edits. Profile IDs, bundle versions and provenance stay
outside computation keys. Editing procedure text affects its template branch
and, for scheduled calls, the composed listing.

```rust
let registry = profiles::Registry::local();
let job = registry.initial_job();
let resolved = registry.resolve(&job)?;
resolved.update_plate(&mut plate);
let options = resolved.options;
let plan = engine.plan_in_area(
    &plate, options.slice, options.strength, &object_overrides,
    options.planning, resolved.area,
).with_procedures(resolved.procedures);
```

The adapter uses standard-flow entries, one active tool and classic walls.
The process supplies the pattern and direction of the infill, wall resolution,
outer and inner wall speeds, first-layer speed and first-layer bottom fill
speed. Above the bed, bottoms use the internal solid speed, and top surfaces
have their own. Imported aligned, nearest, random and back seams map to
Aligned, Nearest, Random and Rear, and front seams of other slicers to Front.
A process without a place for seams gets Studio's default, aligned. Any other
name produces a warning and gives Rear. `print_sequence` sets **By layer** or
**By object**, `enable_arc_fitting` whether curves become arcs, and
`ensure_vertical_shell_thickness`, `bridge_angle`, `bridge_flow` and
`thick_bridges` the shells and bridges. The reach of the print head comes from
`extruder_clearance_max_radius`, `extruder_clearance_height_to_rod` and three more
settings of the printer. Without them it is Studio's default: 68 mm to each side, and rods
40 mm above the nozzle. Relative
role widths use the base process width. Old names of settings, and percentages that
Studio does not read any more, are dealt with in each file before its settings go over
those of its parents, as in Studio. Vendor compatibility expressions
are listed as unevaluated. The viewport uses plate coordinates. The emitter
adds the original bed origin once. For the single-tool X1 Carbon policy it
subtracts the imported `extruder_offset` on the approach and model motion.
Probe bounds, thumbnails, contact metadata and vendor macros keep their
original coordinates. Generic listings assume firmware-managed offsets.
The listings in Slices are for inspection. The X1 Carbon profile composes
its own procedures. A separate [local export](#local-x1-carbon-g-code-export)
checks the selected profile, plate and executable before saving.
Other models use generic machine actions with independent template previews.

## How slicing works

### Which algorithms make the paths

**Bambu Studio's algorithms** make the paths of every plate without one of the
options below. They are [ports](docs/studio-ledger.md) of Bambu Studio 02.09.02.62
that run as [stages of their own](crates/slicer/src/native), and the default for
the built-in processes and for imported ones of all vendors. For an X1 Carbon
they give the printer [the same program](docs/studio-parity.md), byte for byte,
unless a setting has [no port](docs/studio-ledger.md#not-ported). Other printers
use the same algorithms for the paths, but their G-code is our own generic
listing, as it is with **Marlin** or **Klipper** as the firmware.

**Our older algorithms** make the paths of the whole plate if one object asks
for something that Studio does not have:

- a **Path order** other than **Studio**,
- a **Travel** that always lifts,
- a **Wall seam** at the **Front**,
- a **Bead shape** other than **Rounded**,
- a **Max infill turn** other than **Auto**,
- **Bridge detection** off,
- a place above or below the bed.

A Rust caller can also leave out the skin patterns or the Classic walls, or cut
from the origin of the mesh. No profile does. **Slices** names the first object
and setting in the way, and settings that [have no effect](docs/studio-ledger.md#options-of-our-own)
then, also those of a profile that have no field.

The older algorithms are frozen: they get no more work, and each is removed once
nothing needs it. These parts of the page describe them, and Studio's only where
they say so: the first four collapsed sections of
[the graph of stages](#the-graph-of-stages),
[top and bottom skins](#top-and-bottom-skins),
[vertical shells](#vertical-shell-reinforcement), [bridges](#bridges) and
[print planning](#print-planning).

This is the way through Studio's algorithms:

```mermaid
flowchart TD
    accTitle: From the mesh to the listing with Bambu Studio's algorithms
    heights["Layer heights"] --> cuts["Contours"]
    cuts --> slices["Slice closing, Footprint, Bottom repair"]
    slices --> walls["External walls, Classic walls, Arc fitting"]
    walls --> types["Surface types"]
    types --> shells["Vertical shells"]
    shells --> external["External surfaces"]
    external --> bridges["Infill bridges"]
    bridges --> fills["Fill groups, Fills"]
    walls --> seams["Seam points, Aligned seams"]
    seams --> order["Print order"]
    fills --> order
    brims["Brims"] --> order
    order --> travel["Travel moves"]
    travel --> speeds["Path speeds"]
    speeds --> text["Layer G-code"]
    text --> fan["Part fan"]
    fan --> listing["Listing"]
    listing --> time["Print time"]
    time --> code(["G-code"])
```

Up to **Fills** and the seams the stages run layer by layer for one object,
except [those that need all layers](docs/studio-ledger.md#stages-for-a-whole-object-or-plate).
From **Print order** on they are about the plate, and each layer reads what the
layer before it left. If objects are printed one after another, the layers of
the first object come before those of the next. **Listing** and **Print time**
exist only in an X1 Carbon print.

Each of these stages has a card in **Slices**. It counts what the stage gave for
the layer, says whether that differs from the previous preview and names the
setting behind the change, also if the layer has nothing left. Select it to see
its areas, lines or points in place of the paths. **Layer heights**, **Layer
G-code** and **Part fan** have only text. **Listing**, **Print time** and
**G-code** are about the whole print and have no result for a layer.

In an X1 Carbon print every stage that runs has a card, with Studio's algorithms
and without. The few without one are listed with the reason in `WITHOUT_CARD` in
[`combinations.rs`](crates/app/src/inspector/graph/combinations.rs), and a test
checks the list with several settings.

### The graph of stages

`slicer::Slicer::plan` builds an immutable DAG of typed Rust ports for the
visible objects. `Slicer::plan_with` also accepts explicit `Planning` options.
Arrows show which results a stage reads. Independent branches can run
in parallel, and a cached result can satisfy more than one branch.

```mermaid
flowchart TD
    accTitle: From model geometry to a checked G-code listing
    mesh["Mesh and layers"] --> paths["Object paths"]
    paths --> plate["Plate routing"]
    placement["XY and print order"] --> plate
    limits["Bed and motion limits"] --> validation(["Validation"])
    plate --> validation
    plate --> machine["Machine planning"]
    settings["Printer and filament"] --> machine
    machine --> estimate(["Estimate"])
    machine --> job["PrintJob"]
    job --> code["G-code"]
    code --> replay(["Replay checks"])
```

For example, moving a model in XY changes the inputs to **Plate routing**.
Its **Object paths** still match the cache. Expand a section to see
where other settings enter the graph. The diagrams group related stages
and include optional branches. **Slices → Pipeline** shows the actual
graph for the selected object and profile.

The next four sections show the older algorithms.

<details>
<summary>Object geometry, walls and skin masks</summary>

The slicer cuts the mesh once for the stack of layer planes. Each layer
then has its own regions, walls and fill partition. The two
[skin masks](#top-and-bottom-skins) read separate windows of layers.

```mermaid
flowchart TD
    accTitle: From batched cuts to per-layer walls and fill
    mesh["Mesh, transform and Z"] --> cuts["Batched contours"]
    planes["Layer heights and plane policy"] --> cuts
    cuts --> regions["Layer regions"]
    regions --> walls["Wall loops"]
    regions --> upper["Top mask"]
    regions --> lower["Bottom mask"]
    above["Layers above"] --> upper
    below["Layers below"] --> lower
    walls --> paths(["Wall paths"])
    walls --> area["Interior with overlap"]
    area --> split["Split fill"]
    upper --> split
    lower --> split
    split --> fill(["Sparse and solid areas"])
```

[Classic walls](#print-planning) can limit the inner loops at exposed tops.
Accepted variable-width gap paths reserve space before overlap is applied.
Optional slice closing precedes region construction. Optional path
simplification leaves the original wall loops available to other stages.

</details>

<details>
<summary>Shells, infill and bridges</summary>

[Vertical shell reinforcement](#vertical-shell-reinforcement) uses adjacent
faces and wall sections to protect thin slopes. An internal
[bridge](#bridges) can depend on infill below it, while the infill needs
to leave room for the bridge. Provisional guides break that dependency
cycle. Only the final paths reach the printer.

```mermaid
flowchart TD
    accTitle: Planning a bridge over sparse infill on the layer below
    partition["Fill partition"] --> reinforced["Reinforced fill"]
    shell["Vertical shell"] --> reinforced
    reinforced --> seeds["Bridge seeds"]
    adjacent["Adjacent regions and fill"] --> seeds
    seeds -->|Internal spans| guides["Provisional guides below"]
    sparse["Original sparse area below"] --> guides
    guides --> direction["Direction guides"]
    direction --> spans["Bridge areas and angles"]
    seeds --> spans
    history["Recent bridge footprints"] --> spans
    spans --> rims(["Fill below"])
    spans --> air(["Air bridges"])
    spans --> rows["Internal rows"]
    rows -->|Land on tracks below| land(["Internal bridges"])
```

The bridge footprint determines rims and residual sparse fill below it.
Air bridges turn on their anchor banks. Internal rows land on actual
tracks below. Sparse connections read wall paths and inset contours.
Solid continuity uses narrow strokes, covered rows and sub-top solids.

```mermaid
flowchart TD
    accTitle: Independent sparse, internal solid and skin paths
    fill["Remaining fill"] --> sparse["Clip sparse lines"]
    sparse --> connect["Connect infill"]
    connect --> fitted(["Fit sparse paths"])
    fill --> solids["Internal solids"]
    solids --> continuity["Solid continuity"]
    continuity --> seams["Shell seams"]
    seams --> speed(["Floating shell boundaries"])
    fill --> skin["Remaining skins"]
    skin --> top["Top rows"]
    top --> gaps(["Top gap paths"])
    skin --> bottom["Bottom rows"]
    bottom --> turns(["Bottom turns"])
```

</details>

<details>
<summary>Seam alignment and local path order</summary>

Aligned seams use information from the whole object. Scoring and wall
starts still have per-layer keys. A fixed seam skips the alignment branch.

```mermaid
flowchart TD
    accTitle: Object-wide seam alignment and per-layer route candidates
    walls["Wall contours"] --> candidates["Seam candidates"]
    candidates --> scores["Scores per layer"]
    visibility["Mesh visibility"] --> scores
    sections["Current and previous cuts"] --> scores
    scores --> alignment["Align across layers"]
    alignment --> targets["Wall targets per layer"]
    candidates --> targets
    targets --> starts["Wall starts"]
    bands["Wall loops and speed bands"] --> starts
    starts --> gaps["Gap starts"]
    starts --> local["Local order"]
    gaps --> local
    fill["Fill paths"] --> local
    nesting["Nesting and island order"] --> local
    local --> routes(["Local route candidates"])
```

The [route candidates](#selecting-routes-across-visits) refer to the same
geometry by path index and orientation. Plate placement enters later.

</details>

<details>
<summary>Plate routing, retractions and travel</summary>

The [plate planner](#print-planning) schedules nonempty visits by layer
or by object. It compares available routes using their endpoints, costs
and relative XY positions. The chosen orders determine which gaps need
travel.

```mermaid
flowchart TD
    accTitle: Scheduling visits and planning moves between deposits
    orders["Local orders and print sequence"] --> schedule["Visit schedule"]
    schedule --> selection["Select routes"]
    candidates["Candidates and relative XY"] --> selection
    selection --> placed["Placed paths"]
    offsets["Instances and XY offsets"] --> placed
    placed --> deposits["Deposits and gaps"]
    schedule --> deposits
    deposits --> decisions["Retraction decisions"]
    links["Eligible infill links"] --> decisions
    decisions --> wipes["Wipe paths"]
    decisions --> hop["Hop crossings"]
    wipes --> transfers["Transfers"]
    hop --> transfers
    decisions --> transfers
    transfers --> motion(["PrintPlan"])
    deposits --> motion
```

Infill links depend on selected gaps, internal regions and walls. Wipes
follow deposited paths, and hop checks use placed crossing areas. The
schedule also puts extrusion fits in print order for volume calculations.

</details>

<details>
<summary>Machine limits, material and time</summary>

[Machine planning](#machine-planning) converts geometry to volume and
motion. Filament diameter converts deposited volume to filament length.
The motion branch accounts for retract stops, cornering and optional
slowdown.

```mermaid
flowchart TD
    accTitle: Material and motion inputs to the estimate
    plan["PrintPlan"] --> extrusion["Extrusion volume"]
    fits["Ordered fits and bead shape"] --> extrusion
    extrusion --> filament["Filament length"]
    diameter["Filament diameter"] --> filament
    extrusion --> speed["Speed by role and flow"]
    plan --> limits["Motion limits"]
    plan --> retract["Retraction, wipe and prime"]
    limits --> kinematics["Kinematics"]
    speed --> kinematics
    retract --> kinematics
    kinematics --> timing["Timing"]
    extrusion --> timing
    retract --> timing
    timing --> estimate(["Estimate"])
    filament --> estimate
```

Overhangs can limit speed. Travel distance and exposed tops can change
acceleration.
With the **Studio** path order the accelerations come from **Travel moves** and
the speeds from **Path speeds** and **Layer G-code**, after Studio's cooling, and
there is one motion solve. In an X1 Carbon print the time of the estimate comes
from **Print time**, which reads the finished listing.
Validation checks the plan against bed and motion constraints, with
optional shell, island and span checks. It can run independently of the
estimate.

</details>

<details>
<summary>Print jobs, firmware and X1 Carbon procedures</summary>

The [print job](#print-jobs-and-g-code-inspection) brings together the
motion body and the heating, fan, startup and shutdown plans. The
firmware policy chooses one output branch.

```mermaid
flowchart TD
    accTitle: Building a firmware-independent job and choosing an emitter
    motion["Motion and extrusion"] --> commands["Commands"]
    times["Layer times"] --> cooling["Cooling"]
    commands --> job["PrintJob"]
    setup["Lifecycle and thermal plans"] --> job
    cooling --> job
    job --> generic(["Generic G-code"])
    job --> composition["X1C composition"]
    hooks["Scheduled hooks"] --> composition
    composition --> listing(["X1C G-code"])
    controls["Tags, progress and limits"] --> listing
```

[X1 Carbon composition](#x1-carbon-composition) uses the plate layout,
hook schedule and [vendor procedures](#inspecting-vendor-procedures).
Final motion times drive progress updates, or Studio's estimate of the listing
with the **Studio** path order. There the listing consists of the texts of
**Layer G-code**, and the fan follows **Part fan**. Both emitters use the linear
extrusion mapping, flow limit and formatting options.

</details>

<details>
<summary>Replay, checks and local export</summary>

[Replay](#g-code-replay-and-checks) parses blocks in parallel, then
propagates machine state in listing order. The checks compare the emitted
moves with the plan. They never feed back into the emitter.

```mermaid
flowchart TD
    accTitle: Checking a listing before local X1 Carbon export
    listing["G-code listing"] --> blocks["Listing blocks"]
    blocks --> parse["Parallel parsing"]
    parse --> replay["Ordered replay"]
    replay --> flow["Check flow"]
    replay --> moves["Check moves"]
    parse --> limits["Check controller limits"]
    listing --> hooks["Check X1C hooks"]
    flow --> checks["Preview checks"]
    moves --> checks
    limits --> checks
    hooks --> checks
    checks --> eligible["Export eligibility"]
    policy["Profile, bed and coverage"] --> eligible
    audit["Vendor policy and instructions"] --> eligible
    eligible --> file(["Approved X1C file"])
```

[Local export](#local-x1-carbon-g-code-export) writes the X1C file only
after the listing passes the export checks. The
[offline plate archive](#offline-x1-carbon-plate-inspection) combines
the reviewed listing with thumbnails and typed metadata.

</details>

Headless callers can stop at `plan.print` for geometric motion,
`plan.commands` for the motion body or `plan.job` for the complete
firmware-independent job. `Slicer::slice` evaluates `plan.estimate`,
`plan.validation`, `plan.gcode` and any attached procedures, replay and
export checks together. The report retains the estimate in `run.value`,
resolved motion and diagnostics in `machine`, assembled geometry in
`plate`, the `layer_times`, `thermal` and `cooling` plans, the typed
`commands` and `job` artifacts, formatted `gcode` and an execution trace.

Imported and built-in profiles use `slicer::SectionZ::Centered`. As in Studio,
the slicer subtracts the volume center from each vertex height, then
restores its position on the plate in single precision. This rounding
can put an apparently coincident face on either side of the plane.
On exact ties, `mesh::PlaneSide::Below` takes the section just below
the plane. An upper face stays in this layer and a lower face starts
in the next one. **Contours** shows both choices. Neither moves the
requested plane or changes the stored mesh. The default `slice_mesh`
uses direct coordinates and `Above`. Call `slice_mesh_on` for explicit
control, including `Solid` to keep both kinds of horizontal face.

Local XY paths use integer micrometres. The slicer unions closed contours
using positive winding and offsets each region inward. The outer wall is
half its width from the edge. Adjacent walls are separated by the mean
of their pitches. With **Rectangular** beads, pitch equals width.
At a line width of 0.45 mm
the first two wall centre lines then lie 0.225 mm and 0.675 mm from
the boundary. The remaining area starts at 0.90 mm. Offsets expand holes,
and walls stop where the feature disappears. Open contours are flagged
and visible in the Contours node, but excluded from regions. Rectilinear
infill alternates X and Y each layer. At 15% with a 0.45 mm sparse width,
the nominal pitch is 3 mm.
With the **Studio** path order, **Infill pattern** also has Studio's grid and
gyroid for the sparse areas, and **Infill direction** turns the lines of all
infill but bridges. Where Studio's algorithms do not make the paths, these two have
no effect, and a note below them says why.
**Bridge angle** turns the lines over air. 0 leaves the direction to Studio's
rules, and 180 is along X. The older algorithms use the job's **Bridge angle** for
all objects. Only the angle of a single object has no effect there, and a note says
so. Imported processes bring all three settings.
With **0 wall loops** the infill reaches the edge of the part. There are no
seams, no gap fill and no overlap with walls. Zero sparse density
keeps walls and skins.

Imported and built-in profiles select `BeadShape::Rounded` in Planning.
For supported lines, a rectangle with two semicircular ends gives a pitch
of `width − height × (1 − π/4)`, following [Studio's flow geometry](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/Flow.cpp#L175-L203).
Width must be at least the layer height. Classic offsets retain the fractional
part of the pitch through the wall and fill boundary calculations. Sparse
scanlines use Studio's 10 nm spacing precision until the final coordinate
snaps to micrometres. Their
grid is anchored to the source mesh centre in object space. Extrusion
uses the unrounded area. Geometry depends on the effective line dimensions for
each layer, so a change isolated to the first layer can reuse later walls.

The optional **Infill overlap** stage expands the remaining interior before
splitting the fill roles. The imported `infill_wall_overlap` percentage
uses the mean pitch of the innermost wall and solid fill, following
[Studio's overlap convention](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/PerimeterGenerator.cpp#L1294-L1321).
The X1C Standard profile uses 15%. Only whole percentages are supported.
Absolute nonzero distances produce an import diagnostic. The stage rejects
an extension past the last wall centre and is bypassed with zero overlap or
zero walls. Changing overlap reuses the walls and the top and bottom masks.

**Footprint** applies the process setting `elefant_foot_compensation`
(`Planning::elephant_foot_um`) before generating walls and the fill boundary.
As in [Studio's object slicing](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/PrintObjectSlice.cpp#L2184-L2216),
this is an inward correction on the bed layer. Zero bypasses the stage.
The X1C Standard profile requests 0.15 mm. Classic uses
[Studio’s local clearance rule](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ElephantFootCompensation.cpp#L544-L624).
The minimum contour width is the first wall width plus its bead spacing.
We sample each island and its holes at intervals up to 0.5 mm, divide the
available clearance between opposing sides and smooth the inset over a
0.4 mm band. If the result would erase or split an island, we retain its
original contour. The basic wall generator still protects possible line
centres directly and rejects corrections larger than the first line width.

Select layer one in the graph to compare **Regions** with **Footprint**.
On the detailed Classic branch, **Footprint** corrects the 10 nm section
and publishes both the corrected samples and a micrometre outline. Slices
compares the producer’s fingerprint even when the displayed outline looks
unchanged. Classic uses those samples for its wall offsets. Later layers
pass through `LayerPort::map_first_only` without compensating or copying
polygons. Both skin masks still read the original regions.

**Slice gap closing radius** under Strength acts on each object's closed
contours independently, before the wall inset and face masks. The Bambu
default of 0.049 mm closes slots narrower than 0.098 mm. Zero closes
nothing. The
[Slice closing stage](crates/slicer/src/slices.rs) reconstructs the
closed cuts on a 10 nm grid, closes gaps and simplifies at 2.5 µm.
With a **Wall resolution** of 0 or 1 µm it keeps every corner, as Bambu
Studio does. With the older algorithms the stage only exists if closing is
active and the resolution is above 1 µm.
The [port of Studio's closing](crates/studio/src/slices.rs) removes
short backtracks, then offsets each contour and hole separately.
For a corner whose normal changes the offset by less than one working
unit, it keeps the incoming normal. This also applies during shrinkage.
A hole with a flat minimum starts at the left endpoint of that edge,
matching the opening vertex used by Studio's polygon sweep. That choice
affects which corners survive simplification. The mesh cutter evaluates
the same welded edges on the working grid. It subtracts the
[mesh centre](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Model.cpp#L3527-L3545)
in single precision, then applies the fractional part of the volume
transform to the scaled XY endpoints. The [integer offset](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L83-L99)
returns after interpolation. Only skipped vertices that can change the
fine contour enter the fine detail key.

Imported and built-in profiles use [centred XY sections](docs/x1c-validation.md#centred-xy-sections-and-seam-contours).
`SectionXY::Centered` subtracts the full mesh centre before closing and
rounding the material outline. Otherwise even the sign of a rounding tie
could depend on the authoring origin. `Placement` combines the centre
with the instance translation before rounding it once for all paths and
support masks. The raw cuts, mesh audit and visibility samples retain
their source coordinates. **Slices → Plate** shows the mesh and path
translations separately. Direct sections keep the original origin.
**Slices → Contours** shows the original cuts. **Slice closing** reports the
fine result's fingerprint and previews its micrometre projection. **Regions**
keys that projection separately. See [Studio's mesh slicer](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/TriangleMeshSlicer.cpp#L1984-L2004).

### Top and bottom skins

This section is about our [older algorithms](#which-algorithms-make-the-paths).
With Studio's, look at **Open tops**, **Surface types**, **External surfaces**,
**Small sparse areas**, **Sub-top surfaces** and **Fills** instead.

For Classic walls, **Only one wall on top** can limit the wall count on
all exposed tops, just the last layer, or neither. There is a separate
first-layer switch. The [Classic branch](crates/slicer/src/classic/top.rs)
caches the first loop. **Top wall limits** uses the neighbouring contours
only on layers that need the comparison. The cut and the remaining inner
wall offsets use the same fine centres, preserving the precision of other
islands when a cap is cut. The default 200% threshold
expands the upper contour by the greater of the outer pitch and inner
width on each side. See [Studio’s perimeter generator](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PerimeterGenerator.cpp#L1131-L1191).

With native projection and a top depth of three, the mask on layer 5
contains material missing from **any** of layers 6–8. The bottom mask looks down
instead. The slicer treats missing layers beyond the object as air. This
also catches internal cavities, ledges and overhangs. Each mask reads only
normalized regions from its own object, independently of wall settings.

**Split fill** clips the masks to the area inside the walls, assigning top
skin first, then bottom skin, then sparse infill. Overlapping skins in thin
parts get one set of lines. Solid lines alternate X and Y with the layer
and use a pitch no greater than the active solid width (0.45 mm by default).
Each area has its own fingerprint.
Only a change in its geometry or path settings requires new lines. A
density edit leaves both masks reusable. With bridge detection enabled,
density can change the landing distance and the remaining solid areas.

Imported and built-in processes enable
[explicit surface classification](crates/slicer/src/skin/surfaces.rs)
through `Planning::surfaces`. **Prepare surfaces** reserves the bottom of
a thin membrane first and records exposed faces separately from buried
solid material. Small sparse islands become solid using their net area
after subtracting holes. A density of zero disables this promotion.
After reinforcement the external faces grow through connected material
with separate limits for buried solid and sparse fill. Bridges then claim
their material before the remaining solid, skin and sparse rows are made.
Each partition has its own layer fingerprint.

**Monotonic sub-top** uses the imported `sub_top_surface_pattern` and
can be overridden per object. **Slices → Sub-top solids** shows the
internal islands supporting a top on the next layer. The top must survive
a 1.5 mm inset. Overlap with its original footprint must survive a
half-pitch inset. [Studio's test](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L6002-L6076)
selects the whole island. **Solid continuity** reuses its fitted strokes,
joins returns around holes and keeps the monotonic pass directed during
routing. These paths still print as internal solid infill.

For a **Monotonic line** top with gap fill enabled, the top rows use a
fixed grid in object coordinates and the wall-free area. **Unfilled top**
subtracts each row's spacing with flat ends. It keeps both opening
operations on the 10 nm grid before **Top gap paths** traces the
thin residuals. The [row scheduler](crates/slicer/src/skin/traversal.rs)
keeps the split and merge order around holes. The [gap planner](crates/slicer/src/planning/monotonic.rs)
attaches residual tracks to row ends and scores orientations by folds
and link distance. With Studio routing, each independently ordered top pass
keeps its own gap placement decisions. Inner crossings determine precedence
and the distance between regions. A single region compares the internal
costs of both directions. Multiple regions use Studio's seeded
[ant colony search](crates/slicer/src/skin/traversal/ant.rs). More than
256 regions use the linear-space scheduler to bound memory. The same
search constructs monotonic bottom and sub-top passes independently
of top routing. Perimeter gaps remain available for independent routing.

After ordering, **Place deposits** identifies adjacent rows of the same top
pass. A level gap up to three bead widths can form a
[zero-flow link](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ExtrusionEntity.hpp#L671-L724).
Both rows must share the same object, layer, width and height. Inserting a
gap fill path or starting another pass breaks the sequence. **Transfers**
keeps each direct link as one travel move with no retraction or lift.
A forced lift takes precedence. A reverse wipe across the link still needs
support from the deposited rows.

The **Monotonic** bottom branch fits each island separately. **Bottom rows** remains available when a wall edit only changes
legal turns. Reciprocal links along the same inset can join consecutive
strokes on one scanline into a run before building the ordering constraints.
The join follows the contour around the recess, subject to wall clearance.
If clearance fails between adjacent rows of bottom or internal solid
fill, [the sweep](crates/slicer/src/connect/sweep.rs) can fit one arc
on a Classic turn within the wall resolution. The fit keeps both
crossings. Every chord must stay inside the fill and clear the printed
walls. Scheduling still uses the original contour costs.

Bridge, bottom and internal solid rows share an integer fit on the 10 nm
grid. The first row uses half of the sum of the fitted pitch and Studio's
0.1 µm tolerance. Each position is projected to micrometres independently.
Connected runs retain fitted widths through contact checks, preview and emission.
See [Studio’s monotonic passes](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L3255-L3873).

### Vertical shell reinforcement

**Process → Strength** exposes three controls for the job or the selected
object. A local choice that matches the inherited value clears the override.
Imports read all three settings. Studio's defaults hold where they are absent
and in the built-in profiles: all three are on.

With the **Studio** path order these settings go to Studio's algorithms, whatever
their value. **Enabled** fills all that a slope would leave open. **Partial**
leaves out the walls of neighbouring layers. **Disabled** still makes the layers
above bottoms and below tops solid, as far as each has infill there
(`discover_horizontal_shells()`). Without **Detect floating vertical shells** no
part of a line prints at bridge speed, but its start still avoids places without
support. In presets a value of 0 for `ensure_vertical_shell_thickness` means
**Partial**, as in Studio.

The rest of this section is about our [older algorithms](#which-algorithms-make-the-paths).
- **Ensure vertical shell thickness** uses `Planning::vertical_shell`.
  **Disabled** keeps the original skin partition. **Partial** projects
  exposed top and bottom faces. **Enabled** also intersects neighbouring
  post-wall interiors to find material needed beneath or above walls.
  **Classic fill** retains the overlap boundary at 10 nm. **Project fill**
  publishes the 1 µm outline to skins and infill. The projection applies
  skin exclusions to the fine interior, then keeps the wall intersection,
  projected faces and opening on that grid. The final partition shares
  the object grid with the original sparse and solid masks.
  Select **Vertical shell** to see the source used on each layer.
  Layer counts and minimum thickness determine the projection window.
  Zero layers disable that side. A single skin can anchor into the
  adjacent slice. **Reinforce fill** moves only the extra mask from sparse
  to solid before bridge detection.
- **Detect narrow internal solid infill** selects internal components
  that disappear after a 3 mm inset. Exposed skins keep their original
  paths. **Narrow strokes** fits the bead count and widths inside the
  wall boundary. On a centre bead shared between two sides, the first
  boundary site visited determines the direction of the open chain.
  A short change in bead count can be absorbed only if the connected
  branches fit the replacement widths and return to the same threshold.
  Across a narrow waist, the [central edge walk](crates/slicer/src/solid/bands/skeleton.rs)
  follows short shoulders and level runs between matching zero-count
  ends. A paired transition can disappear while the width check still
  prevents extrusion through the subminimum section. Terminal ends
  have a separate length check.
  **Solid strokes** checks long edges against the lower
  sparse region. For classified surfaces, a strand crossing a long edge
  splits the unsupported interval at its footprint. Where an unsupported
  interval still exceeds 6 mm, a multi-bead island can switch to shorter
  transverse strokes. The inspector reports the number of affected
  islands. **Solid continuity** connects eligible strokes
  before **Shell seams** tests the preceding sparse strands. On a
  partially supported floating loop, the first start in each fitted
  island uses the longest supported stretch. Later loops use the
  nearest start of a supported stretch, measured from the preceding
  exit before seam clipping. The search wraps around the closing
  vertex. Fully supported loops inside the lower sparse bounds keep
  the first junction visited by the skeleton traversal. Outside those
  bounds, later loops can use the nearest vertex.
- **Detect floating vertical shells** acts on those narrow paths.
  Overlapping the preceding sparse region selects the vertical shell
  speed. Detection additionally marks unsupported runs of open paths
  for bridge speed. It merges gaps shorter than 2 mm and then drops short
  unsupported runs. Inspect **Floating shells** to see those edges in
  pink. Switching detection off preserves the shell geometry and order.
  A percentage `vertical_shell_speed` follows the internal solid speed.
  Editing the speed in mm/s sets an absolute override.

The **Bridge rims** stage reserves one solid pitch where the next internal bridge
meets the perimeter. It reads the next bridge footprint and the current fill
partition before final sparse clipping. The split faces preserve vertices
where the solid and sparse zones meet a sloping wall. After an internal
bridge cut, the stage also carries the 10 nm remainder through rim removal.
[Sparse contact](crates/slicer/src/solid/contact.rs) can recover a
sub-micrometre strip from the original shell cut when every selected
component and its holes still match the public mask. A trim, air bridge
or reassignment keeps the existing ordered subtraction.
**Solid strokes** checks narrow islands against this mask one layer up.
**Slices → Bridge rims** shows the contact fingerprint separately from
the printable sparse mask. The landing search consumes the completed
sparse and solid chains.
This keeps the graph acyclic. With narrow detection off, the rim uses
ordinary solid lines. The rim and sparse chains stay cached across
detector edits. Placement and speed edits reuse all local paths.

**Slices → Narrow strokes** shows the untrimmed centre lines, the range
of extrusion widths, fitted loop openings and counts of variable-width,
offset and filtered islands. The Classic branch clips its original
10 nm boundary before cleanup. It requires a unique match to each
printed island and its holes, then checks the subdivided tracks in
both masks. With explicit surface classification the [segment diagram](crates/slicer/src/solid/bands/skeleton.rs)
uses local thickness to place paired tracks and odd centre beads.
A shallow medial edge can start at the tip of a taper. Its first
printable track starts at the transition to the minimum feature size.
The nozzle width and the taper angle still constrain the transition.
[Width distribution](crates/slicer/src/solid/bands/spacing.rs) uses
the solid line spacing, its physical width and the nozzle diameter.
[Joining](crates/slicer/src/solid/bands/junctions.rs) stays within an
inset and checks the material including holes. The simplifier tests
accumulated area error even on long, almost straight runs. Its
[short-edge rule](docs/x1c-validation.md#short-solid-segments) uses
the distance from the last retained junction and preserves reversals.
Ambiguous diagrams
and native projected masks use concentric offsets. This layer output
can be reused when the sparse pattern below changes.

**Slices → Solid strokes** combines those tracks with covered rows
and tests support. Only narrow components read the preceding sparse mask.
Only long fitted tracks can require the preceding connected infill at
this stage. Buried material gets a separate raster even on layers with
an exposed top. With native projection, a top raster joins this branch
only when the layers above and below cover the entire mask. Only covered
rasters need the layer's fill direction.

**Shell seams** uses the mesh bounding box centre to open ordinary
closed variable-width loops. The [opening candidates](crates/slicer/src/solid/bands/openings.rs)
are the original simplified junctions before subdivision for width
changes. The centre and those candidates only enter the stage key
on layers that use them. Floating loops use
the preceding sparse support. When a supported interval wraps across
the start of the loop, the repeated closing vertex participates in
tie breaking. Moving an instance on the plate preserves both choices.

**Slices → Solid continuity** compares the stroke and chain counts per
object and layer. A curved strip can follow the post-wall boundary at
half the fitted bead spacing if a single open path covers it. The
[coverage checks](crates/slicer/src/solid/continuity.rs) bound missing
material and spill, check wall clearance and reject self-intersections.
Wider rasters use the [contour walk](crates/slicer/src/connect/sweep.rs)
to turn between adjacent rows. Native projected rows limit these turns
to three pitches. Fitted dense passes follow the available inset contour
with a wall clearance check. Unpaired ends keep
their original anchors. Ambiguous strips and rows without a valid turn
keep their strokes. Closed loops keep their seams and winding.

The continuity stage reads wall paths only for eligible passes and the
post-wall interior only for strip tracing. **Order paths** considers
[Studio's ordering of path starts](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ShortestPath.hpp#L28-L40)
within an independent buried island. It can reverse complete open
chains. Floating tracks keep their inset constraints. Placement, speeds,
retraction, lifts and G-code stay downstream. See the
[Benchy measurements](docs/benchy-x1c.md#variable-width-narrow-solids).

The [reference fixtures](docs/benchy-x1c.md#rectilinear-reference-cases)
cover the hole, ledge and slope cases and describe the remaining differences
from Studio's variable-width paths.

### Bridges

Imported and built-in profiles enable **Bridge detection** under Planning.
Studio cannot switch it off, so without it our older algorithms make the paths.
The process supplies `bridge_flow`,
`bridge_angle`, `thick_bridges` and `bridge_speed`. The active tool supplies
the nozzle diameter. **Bridge angle**, **Bridge flow** and **Thick bridges** are
together under **Bridges**, below the settings of Quality, for the job and for a
single object. The speed is under Speed. Bridge speed edits reuse geometry and
deposited volumes.

With the **Studio** path order, angle, flow and thickness work as in Studio. A
flow below 1 makes thin bridges narrower and closer together, one above 1 makes
them higher. **Thick bridges** are round threads of `nozzle × √bridge_flow`,
0.05 mm apart, as those over sparse infill always are.

The stages below belong to our [older algorithms](#which-algorithms-make-the-paths),
which make the bridges of all objects alike.
- **Bridge seeds** compares each reinforced fill partition to the layer below.
  Layer one rests on the bed. The external pass finds connected unsupported
  regions in the prepared bottom face. Their anchor banks come from the
  reinforced partition before top expansion and the second minimum-area
  pass. A small sparse pocket can expose a bridge edge even when a later
  pass promotes that pocket to solid. [Clipped waves](crates/slicer/src/geometry/fine/waves.rs)
  grow anchors into adjacent material. The [direction search](crates/slicer/src/bridge/candidates/air.rs)
  uses unsupported edges or the area's short principal axis, subtracting holes.
  On an [isolated span between two banks](crates/slicer/src/bridge/candidates/air/through.rs),
  the direction vote intersects the open bottom face and its complement
  separately with the 10 nm Classic fill. It requires the projected
  island, face and both banks to match the classified masks. This keeps
  rounding along a free edge from creating an apparent third support.
  At a junction shared by two anchor zones the direction test recovers a
  common bridge edge only when the rounded crossing lies on that edge
  within the coordinate grid. At the fill boundary, an exposed edge
  can also retain a rounded split when the bank contains the reverse
  segment and shares the original interior edge. These corrections
  affect only the direction search. Landings still require physical
  bead contact.
  Spans that reach the same patch of support can share a direction within
  10°. Other groups divide the contested area in quarter-pitch steps.
  After anchor allocation, higher directed angles get first claim on
  residual overlap. Bridge rows follow the same decreasing angle order
  before the local route can reorder or reverse whole chains.
  See [Studio’s external surfaces](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/LayerRegion.cpp#L716-L875).
  For covered solids over sparse infill, the [internal pass](crates/slicer/src/bridge/candidates.rs)
  works on the 10 nm grid. It reserves three solid pitches beside
  walls and lower dense material. A whole unsupported island qualifies
  at any size. A partially supported island needs more than nine
  squared pitches of unsupported area. Growth, remnant filtering and
  the final close use the same unrounded solid spacing. The final
  [intersection](crates/slicer/src/geometry/fine/candidate.rs) checks
  both incident edges before resolving a shared top or a horizontal
  rounding tie. A remote hole can otherwise add a vertex and change
  where the direction vote takes its next sample.
- **Sparse guides** clips and connects provisional strands only where
  the next layer has an internal candidate. It uses the same object grid
  and connection policy as final infill. These paths never go to the printer.
  **Guide contours** exposes both insets and the turn fingerprint.
- **Direction guides** shows the pitch, segment count and whether the
  [10 nm walk](crates/slicer/src/connect/sweep/lattice.rs) succeeded.
  Inspect it one layer below the bridge. With fitted Studio sparse
  paths it reconstructs both coordinates of each crossing and follows
  the return contours on that grid. Both fixed and automatic sweeps
  use this walk to [locate the nearest anchor](docs/x1c-validation.md#constructing-bridges-from-the-sparse-lattice).
  Ambiguous crossings or inconsistent chain or turn counts fall back
  to the provisional paths. Only the automatic direction vote uses
  recovered corners in that fallback. Final landing checks use the
  actual paths below the bridge.
- **Bridge areas** follows [Studio’s bridge-over-infill pass](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L2847-L3705).
  The depth of the round bead determines the lower fill window and how
  long prior bridge footprints stay in the scan. The stage clips connected
  sparse guides against the anchor bank. The automatic vote follows
  the sweep direction of identifiable clipped runs. Each internal patch
  samples the nearest segment at Studio's nominal 2 mm interval. The
  [opening of a hole](docs/x1c-validation.md#bridge-sampling-around-holes)
  determines which edge the open sampling walk skips. This ordering
  is local to the vote. The
  [threshold and tie controls](docs/x1c-validation.md#automatic-bridge-guide-directions)
  cover the 10 nm coordinate grid, bounding box traversal and cases
  where reversing a guide changes the vote. The directed vote averages
  radians before rounding the result to thousandths of a degree. Where
  guides are absent, the available boundaries supply the votes. Slices shows clipped
  guide and sample counts alongside the chosen internal angles. It also
  shows how many samples used the [10 nm expansion](docs/x1c-validation.md#sampling-the-expanded-bridge-boundary)
  with a verified lattice walk and a complete Classic fill boundary.
  Split points stay on the outline. Missing corners, changed holes and
  ambiguous projections keep both the original samples and the original
  guide index. A fixed angle skips voting while retaining the anchors.
  Cross sections reach toward
  the nearest anchors and form a new polygon. Neighbouring patches can
  share an axis. When several directions compete without a majority,
  the local tie-break prefers coverage and then shorter unsupported spans.
  When averaging opposing headings would run the bridge within 18° of
  parallel to its guides, the local guard requires an interior guide to
  cross at least one row pitch. Otherwise it unwraps the headings before
  averaging. Both choices can change the angle from Studio's.
  Native projection clips the span to the preceding sparse region. Explicit
  surface classification retains up to 1.5 pitches of landing material.
  Earlier round spans are subtracted before growing the bank. This
  allows a new row to land at an earlier span's edge while the deep
  part stays clear. Open-air spans and exposed tops stay separate.
  Subtracting both bridge masks leaves a disjoint partition for the
  remaining fill. Zero degrees selects automatic directions. An explicit
  angle applies to both roles, with 180° selecting horizontal rows.
- **Internal rows** and **Air rows** fit a separate grid to each island,
  increasing pitch by at most 20%. The directed scan angle in **Slices**
  determines the first corner of the contour walk. If the leading direction
  contains several islands, its 0.1 µm safety offset stays on the 10 nm
  grid through rotation, row fitting and the two turn offsets. The extra
  precision can distinguish two inner crossings that coincide at 1 µm.
  The internal sweep also keeps its limit polygon on this grid when
  deciding whether an intersection is strictly outside a bridge.
  [Internal rows](docs/x1c-validation.md#internal-bridge-row-precision)
  use the 10 nm boundary after clipping to printable fill and removing
  prior groups. If the final ownership, islands or holes disagree with
  that boundary, the affected direction uses its final 1 µm mask.
  **Slices** shows how many islands used the finer grid.
  Air bridges retain the fine outline through closing, bank partition,
  rotation and row fitting. Only the coarse mask enters the bridge
  history for later layers. After testing every original turn for
  contact, **Air bridge turns** can simplify its polyline at the wall
  resolution. It preserves both ends, checks every retained landing
  and rejects a shortcut outside the island.
  Reversing a finished chain is a separate routing decision.
  The fitted width preserves the nominal
  gap. Internal strands and thick external strands start with a circular
  cross section of diameter `nozzle × √bridge_flow` and 0.05 mm extra pitch.
  Fitting preserves the gap between strands. A separate [flow projection](crates/slicer/src/fitted.rs)
  keeps each fitted diameter to 10 nm for volume and independent flow
  replay. The projection follows selected chains through reversal and
  both print sequences. Slices shows the flow diameter alongside the
  micrometre width used for contact, routing and travel.
  Thin external strands start with the solid pitch. We apply the bridge
  ratio to the fitted area. For ratios other than 1, Studio can also
  change the nominal geometry before fitting. See [Studio’s scanlines](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L2825-L2905)
  and [flow adjustment](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Flow.cpp#L160-L177).
  The material multiplier applies once. Nozzle Z stays on the layer schedule.
- **Air bridge turns** and **Land bridges** walk the inset contours.
  They choose the next row before checking support at each turn vertex.
  A failed turn splits the chain at the original row anchors. Both ends
  still need a landing. The next row keeps its traversal direction so
  an eligible return on the opposite bank can survive.
  Air turns can touch a wall bead on this layer or the preceding one.
  Internal spans can land on walls or on the preceding solid, sparse
  and bridge chains, including their turns. The landing scan carries only
  the accepted tracks when the next layer also has internal bridges.
  Only optional extensions into the original sparse region can be
  trimmed to a crossing or omitted. Where the cap centre stays inside
  the same supporting bead, the shortened end keeps one fitted width
  beyond the crossing. Routing can reverse
  a whole chain. **Slices** shows axes, fitted widths, chains, turns
  split for support and adjusted ends.
- **Check spans** independently checks both endpoints of every planned
  bridge against the preceding layer's strokes and earlier walls on the
  same layer. It keeps separate histories per object for both print orders.
  An endpoint without positive projected bead overlap produces an
  `UnsupportedBridge` warning in **Validation**, grouped by object and
  linked to the first offending move. A bridge speed edit reuses this check.

These are geometric heuristics. The masks do not model sag, adhesion,
bridge cooling, the load capacity of an overhang or the maximum safe
unsupported length. The slicer does not generate supports.

### Print planning

Unless it says otherwise, this section is about our
[older algorithms](#which-algorithms-make-the-paths). Settings that both have
mean the same with Studio's, whose stages are **External walls**, **Classic
walls**, **Arc fitting**, **Seam points**, **Print order** and **Travel moves**.

**Classic walls** are enabled for imported and built-in processes. A process
with another kind of walls gets them, too, and its diagnostics say so.
Rust callers select `Planning::classic = Some(ClassicSettings::default())`.
`Planning::default()` keeps simple offsets. Classic reduces the width of
small narrow loops and removes inner offsets that would squeeze two
beads into the space for one. With **Detect thin walls** enabled in
Strength, the generator also finds single tracks where an outer loop
cannot fit. The X1C preset leaves this switch off.
**Detect overhang walls** under Strength can be switched off for the plate or for
an object. Walls are then plain loops at their own speed, also over air.
**Check islands** still looks for what has nothing below it.

In **Slices**, inspect **Wall gaps** between walls. With nonzero
sparse density a trial offset also finds gaps beyond the last wall.
Classic retains 10 nm coordinates through the gap opening and Voronoi
calculation. Slices shows the corresponding micrometre outlines. A thin
gap can change bead width even when both preview contours look identical.
**Gap axes** shows the medial axis of each region, including its holes.
The [axis walk](crates/slicer/src/classic/axis.rs) follows the single
remaining unused branch at a junction, as in [Studio’s edge traversal](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Geometry/MedialAxis.cpp#L543-L586).
With multiple choices the chain stops there. A later chain may pass
through once the other branches have been used. This determines which
tips can extend to a boundary before pruning short arms.
Width grouping follows the seed direction of the axis before each
reversible chain returns to traversal order. When a new width exceeds
the allowed range on an unsplit edge, its starting width seeds the next
range. Narrow solid paths use the same rule. Studio routing presents
open gap runs in their original seed order to break ties at shared ends.
**Gap paths** shows the result of applying **Minimum gap path** in
Strength without rebuilding the axes. Both Strength controls allow
per-object overrides.
**Gap coverage** removes the footprint of each accepted width run using
square joins and flat ends. The physical contact check still uses bead radii.
**Gap starts** opens closed paths after that subtraction, so seam changes
reuse the fill geometry. Classic projects the exit of the enclosing
island's exterior wall onto a closed perimeter gap. The
[perimeter traversal](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PerimeterGenerator.cpp#L470-L496)
visits a contour after its children. The shared exit gives all routing
modes the same opening even when a router inserts other paths in between.
Thin walls, top residuals and ambiguous islands use the nearest wall exit.
Layers with only open gaps omit the walls and exits from the cache key.
For open gaps this stage also
[fits curves](crates/slicer/src/classic/arcs.rs) one constant-width run
at a time. The ends and all width changes stay fixed. A run keeps its
original vertices if the fit reaches 5% length error or exceeds **Wall
resolution** at corresponding fractions of the two curves. Zero resolution
disables fitting. The result uses straight segments and stays independent
of printer arc support. Routing can reverse a complete open chain with
its widths. Closed loops keep their selected direction.
The downstream flow stage uses the width of
each edge. Changing **Gap infill** speed between positive values reuses
the geometry. Zero disables gap fill and leaves thin walls available.
See the [Benchy comparison](docs/benchy-x1c.md#classic-perimeter-gaps-and-narrow-walls).

**Wall resolution** in Quality enables **Simplify walls** after offsetting.
Zero keeps the original paths. With Studio's algorithms zero is the same as
1 µm, the finest that Studio has. A positive value bounds the distance from
each original vertex to the simplified path. Simple offsets keep the full
interior independent of wall simplification. Classic also reads resolution
when preparing the surfaces, gap masks and fill area.

With Classic overhang detection, **Support cuts** compares the raw walls
with the preceding layer's outline at the configured nozzle diameter.
Orange points mark changes in geometric support. Only the local indices of
these changes enter the two downstream projections. A change to a numeric
feed rate can reuse both.

- [Simplify walls](crates/slicer/src/resolution.rs) retains the original
  start, extrema, seam candidates and fitted endpoints in source order.
  Like [Studio's arc fitter](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/ArcFitter.cpp#L97-L148),
  Classic fits each piece before simplifying it. It keeps the centre,
  sweep and source interval for each arc used in the printable path.
- **Slices → Simplify walls** shows the printable chords in orange. The
  [G1 projection](crates/slicer/src/classic/arcs.rs) targets 1 µm chord
  error or a quarter of the configured deviation, whichever is smaller.
  Tight curves can use fewer chords to keep new pieces at least 0.1 mm
  long. If the rounded path fails, Classic walls can retry with more
  chords on the same circle, preserving both endpoints. Every accepted
  fit stays within the configured deviation at
  corresponding distances along the two paths and within 5% of the
  original length. Failed fits keep their original simplified segments.
  A new crossing, touch, winding reversal or change in containment
  rejects the projection for the layer.
- **Wall bands** maps reach on the original edges to the same fractions
  of each fitted span. It intersects that mask with nozzle reach and
  material contact on the actual chords. **Wall starts** projects an
  aligned target onto the seam contour first and then onto the printable
  path. Wipes, extrusion and replay use the final geometry.

**Sparse contours** caches the two insets on the 10 nm grid. Classic
retains the fractional pitch and uses its original overlap outline when
that projects to the entire current sparse mask. A skin, shell or bridge
cut that changes that mask supplies its own boundary. Object-grid walls
keep their integer pitch offsets. The Slices card draws the free-end
outline in grey and the turn outline in orange. It also shows which
boundary was used, ring counts and the turn fingerprint. Changing the link
length reuses the insets while turning connections off skips both.
**Connect infill** runs the single-line
[Studio rectilinear sweep](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp#L2825-L2949)
on clipped sparse rows. The grid origin uses the source mesh centre at
the same precision as placement. The pitch stays fractional, so rounding
one row cannot shift the next. The sparse area already includes wall overlap.
Free ends lie 5% of a bead pitch inside that area. The contour for turns
is another 45% of a pitch inward. The sweep skips grazing rows that
miss the inner contour. The inspector reports actual extruded turns,
so a skipped clip never counts as a join.

The sweep ranks intersections by edge distance along each contour.
It takes the shorter available link to either adjacent row first.
Equally spaced rows on the same straight edge prefer the preceding row,
even when rounding makes one link look shorter. If neither side is
available, a return along the same contour can connect
two pieces of the same row around a hole. Each stroke is used once.
The local wall check also rejects a return that would run into an
independently simplified wall.

For Classic with wall simplification and Auto connections, **Fit sparse
paths** runs after the final contour walk, including above 80% density.
An explicit local length limit keeps the measured links unchanged.
Studio uses a separate
[40 µm sparse tolerance](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/libslic3r.h#L65-L66)
in [LayerRegion::simplify_path](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/LayerRegion.cpp#L1085-L1101).
It fits arcs first and simplifies the straight sections between them.
The [sparse projection](crates/slicer/src/connect/fit.rs) keeps the
chain ends and checks replacement chords against the printed walls and
the final sparse mask. A new crossing or touch restores the layer's
original chains. **Slices** shows the contour walks with their starts
and highlights the projected segments in orange on the fitted paths.
Provisional bridge guides retain their original intersections.
[Shell seams](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L783-L790)
score openings against the previous layer's contour walk before fitting.
Long-span support, final bridge landings, routing and travel checks read
the printable chains. The [validation corpus](docs/x1c-validation.md)
tracks the effects of curve fitting on both walls and sparse returns.

**Auto** follows [Studio's density rule](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/Fill.cpp#L798-L811).
There is no arc length cap through 80% density. Above 80%, the limit
here is three rounded bead pitches. A positive override limits the entire arc. Zero
bypasses the sweep and uses the original clipped strokes, including their
untrimmed ends. Each object and layer retains both the clips and the
resulting polylines. Support checks and bridge landings use the deposited
segments. Skins and bridge strands retain their own generators.

**Wall seam** under Strength has a button for each of **Aligned**, **Nearest**,
**Rear**, **Random** and **Front**, for the job and for single objects, and
**Avoid seams near overhangs** can be set for one object, too. With Studio's
algorithms the first four are [Studio's](crates/studio/src/seam.rs). **Nearest**
seams are chosen in the order of the print. **Random** ones are not really
random: the same wall at the same place always starts at the same point.
**Front** is our own, so it gives the plate to the older algorithms. They only
know **Aligned**, **Rear** and **Front**: **Nearest** and **Random** then print
at the rear, and seams at the rear do not avoid overhangs. A note below the
setting says so.

The older **Aligned seams** follow [Studio's seam placer](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode/SeamPlacer.cpp)
for classic, single-region objects. With Classic overhang detection and
wall simplification, [Seam contours](crates/slicer/src/overhang/seams.rs)
reads the wall samples, **Support cuts**, the external arc boundaries
from **Simplify walls** and the preceding closed slice. Orange markers
show [intersections](crates/slicer/src/overhang/seams/sections.rs)
with the inset and expanded support boundaries. On these loops Classic
reclassifies the split edges before fitting and simplifying each section.
Other loops reuse the external arc boundaries. Aligned seams retain
the 10 nm positions of unambiguous samples for turns and distance
queries. The selected opening projects onto the printable wall. Speed,
minimum move length and contact checks stay on the printable branch.
In Slices, **Visibility** shows how
exposed each candidate is on the mesh. **Seam points** includes vertices
and long-edge midpoints on external contours and holes. Midpoint spacing,
overhang scores and the alignment radius use the region's external width,
including the first-layer override. Classic can still reduce a narrow
loop's deposited width independently. **Seam scores**
uses visibility, corner angle and support from below. **Avoid seams near
overhangs** extends the penalty by 1 mm along the contour above layer one.
**Align seams** follows compatible points in both directions from each
seed. Reaching the top restarts the search one layer below the seed.
A failed upward search on a populated layer restarts it two layers below.
An empty layer always stops the search. Slices identifies a skipped
layer from actual chain membership. Chains of at least six members use
a weighted cubic spline. Sharp
corners stay close to the selected vertex. **Seam targets** also shows
the inner-wall targets, including the adjustment for recessed corners.

Alignment runs once per object. Only the relevant external positions and
corner references feed each layer's target calculation. XY placement,
infill, wall speed bands, seam gap and path ordering reuse the alignment.
Rear, Front and zero-wall jobs skip these five stages. The visibility
stage reduces large closed meshes toward 16,000 faces using
[short-edge collapse](crates/slicer/src/seam/visibility/collapse.rs).
Closed shells touching at a point or an edge can retain independent
vertex fans. Open edges and inconsistent winding bypass reduction.
Both the 30,000 samples and their 5 × 5 ray grids use this temporary mesh.
The [visibility transform](docs/x1c-validation.md#coordinates-of-the-visibility-mesh)
centres the reduced mesh in XY. Seam scores convert points back to
the source frame for visibility queries only. Slicing and validation use the
original mesh. The shuffle and float operations follow the macOS arm64
reference. Other Studio builds can make different tie choices. Seam painting
and multi-region embedding remain outside this implementation.

**Wall starts** chooses an entry on each final wall loop. Rear and Front
pick the corresponding Y extreme, breaking ties by lowest X. **Wall seam
gap** in Quality trims the end in millimetres. Zero closes the loop. A gap
that would remove a whole wall leaves that loop closed. Imported and built-in
profiles use
[Studio's 15% nozzle default](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintConfig.cpp#L5615-L5622)
when the field is absent, or 0.060 mm on a 0.4 mm nozzle. Explicit zero
still wins. Changing the gap reuses the
wall offsets, nesting and fill. Contact checks and overhang speeds follow
the surviving directed pieces. Select **Wall starts** in Slices to see local
entry points and **Select routes** to see the winning wall-to-wall gaps
under Shorter travel.

**Loop direction** follows the imported process. Bambu Studio's
[`print_in_clockwise`](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp#L6571-L6575)
defaults to counterclockwise, including holes. Rust callers can set
`Planning::loop_direction` to `LoopDirection::Source` (its default),
`CounterClockwise` or `Clockwise`. **Wall starts** and **Gap starts** apply
the direction at the seam. The source contours retain their winding for
offsets and nesting. Widths and overhang limits follow their source edges
even when the seam splits one edge into two.

**Order paths** stores references into the local path sets. **Scanlines**
visits all inner walls first, followed by outer walls, thin walls,
gap fill, air bridges, internal bridges, bottom skin, top skin, internal
solids and sparse chains. It
alternates raster rows around holes and keeps internal solid paths in
generation order. **Shorter travel** starts with that order and tries the
nearest remaining path in batches of up to 256 within a wall depth or fill role.
It can reverse whole chains and individual solid lines while preserving
wall winding. The shorter of the nearest-path candidate and the original
scanlines then gets up to four passes of bounded 2-opt refinement.
This refinement reverses up to 128 consecutive paths within one role and
depth, preserving internal travel distances. This 2-opt pass skips
gapped walls because their entry and exit differ and winding is fixed.
A reversal must shorten the combined entrance and exit without increasing
either of their sorted lengths. That rule avoids extra retraction triggers
during refinement regardless of the configured threshold. This baseline
keeps the first and last paths fixed. The next local stage can offer
alternatives with other entries and exits.

**Studio** is the default for imported and built-in processes. A choice in
**Path order** overrides the profile and stays
when the profile changes. With **Studio**, [Bambu Studio's own algorithms](#which-algorithms-make-the-paths)
make all paths from the slices to the travel moves. **Slices** shows each
algorithm as a stage, or the first object and
setting in the way. With one in the way, **Studio** uses the [island order](crates/slicer/src/planning/studio.rs)
of the current object's slice. **Slices → Island order** shows the contour
points used to chain the islands. The first point is green. The only input
is the layer's normalized regions, so wall count, seam position, infill,
plate placement and machine settings can all reuse it. **Order paths**
assigns each extrusion to the smallest enclosing island, keeping unmatched
entities last. Within each island it orders nested walls and thin tracks,
then chains fill from the last wall exit. Monotonic and concentric passes
keep their direction. If clipping one solid surface against its
wall-free interior leaves several pieces, **Solid strokes** records
their shared origin. Only the Studio route uses this grouping. Within
one island, [ordinary concentric paths](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillConcentricInternal.cpp#L72-L87)
order the accumulated openings after each piece.
[Floating paths](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillFloatingConcentric.cpp#L945-L963)
retain their support order. A sparse or bridge stroke can reverse as a unit.
On open perimeter gaps the planner can visit separate runs of constant
width in either direction. Each run references the original edges and
widths. Wipes, lifts and retractions still belong to transfer planning.
The policy uses the same [chain search](crates/slicer/src/planning/studio/chain.rs)
for the slice points, wall siblings and fill collections. It skips
plate-wide route selection.

**Wall nesting** runs for Shorter travel and Studio with walls enabled. Following
[Studio's classic perimeter traversal](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PerimeterGenerator.cpp#L470-L504),
the planner visits inner offsets before their outer walls, accounting for
holes growing as contours shrink. Disconnected contours, including islands
inside holes, form separate roots. The tree depends only on the current
layer's walls before overhang splitting. Seam, infill and placement edits
reuse it. Missing parents, degenerate loops or more than 1,024 loops on
a layer leave the original depth-based wall order in place.

Shorter travel compares a walls-only regrouping with a route based on
[Studio's island grouping](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp#L5333-L5358).
Each island's walls precede its fill. A path with endpoints on different
islands or outside the contours disables the grouped fill candidate.
Bridges, skins and solids retain their relative order. A gap path can
move between other fill paths or finish the island without crossing
a wall in the order. Sparse chains may
fit between complete solid passes after their walls. They never split or
join during ordering. A subset search checks both directions and every
permutation for up to nine movable sparse chains between fixed neighbours.
Longer runs use bounded nearest-endpoint and 2-opt searches. A candidate
must shorten total local XY gaps including changes of feature. Wipes,
lifts and retractions are planned downstream and can increase on individual
layers. The retraction reader checks skipped infill gaps against all walls of the
layer, including those printed later.

After choosing the island and fill route, **Order paths** makes a final
[directed wall pass](crates/slicer/src/planning/islands/walls.rs). It
searches overlapping windows of up to nine consecutive movable walls.
Each wall has a fixed entry, exit and winding. The search counts every
exit-to-entry distance, including the links to the two fixed neighbours.
It respects the nesting order of contours and holes, walking through
ancestors outside the window. Where the depth-based fallback conflicts
with nesting, the search can keep that island's existing subsequence or
restore tree order. Only strict improvements replace the current route.
Fill paths, visit endpoints and seam locations stay fixed during this pass.

For internal solids the planner follows Studio's
[nearest eligible path rule](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillFloatingConcentric.cpp#L806-L878).
Studio derives precedence from adjacent Arachne insets. Here each strip,
transverse fill or covered raster identifies its own pass. Passes stay in
generation order. A trimmed loop keeps its relative order, supported start and
winding even when its endpoints differ. Within each run of open strokes
the planner tries nearest endpoints from both ends of the run and scores
the two links to neighbouring paths as well as the gaps inside. It refines
the shortest candidate with the same bounded 2-opt search. Only complete
paths can reverse. Speed annotations stay on their original edges.
**Slices → Order paths** compares the summed XY gaps between solid chains
before and after ordering, excluding entry, exit and intervening features.

### Selecting routes across visits

These stages belong to **Shorter travel**. In **Slices → Local routes**, use the
arrows to inspect up to eight [candidate orders](crates/slicer/src/planning/routes.rs)
per object and layer. Green and blue mark the local entry and exit. Orange
shows direct XY gaps. Route 1 always retains the baseline. Each alternative
references the same paths by index and orientation. Previewing a different
route leaves the selected order and G-code unchanged.

**Alternate endpoints** opens either end of a visit, keeping the neighbouring
path at the other side of the window fixed when present. It searches up to
nine consecutive walls, sparse chains or open solids in the same pass.
For an open entry it walks the dependencies and directed costs backwards.
Wall winding, seams and the order of holes relative to their enclosing
contours still apply. Missing wall nesting leaves the wall order unchanged.
Bridges, skins, monotonic sub-top passes and trimmed solid loops stay fixed. Disjoint windows can
combine.

**Whole islands** gives the plate planner a choice of where to start
and finish even when walls and fill alternate. For two through nine
independent islands, the [local search](crates/slicer/src/planning/islands.rs)
groups each contour with its holes, insets and fill. It preserves the
order and direction of every path within each group. It skips this
alternative when nesting is unavailable, a fill path's endpoints do
not identify the same island, or the layer includes thin-wall tracks.
For each possible first island a subset search finds the cheapest
directed route to each possible last island. The internal gaps within
each group are counted once. Only shortlisted routes need expanded orders.

The shortlist keeps the baseline, the cheapest internal route and
a range of endpoints that could shorten links to neighbouring visits.
Both **Local routes** and **Select routes** show how the order was built.
Only the endpoint coordinates and costs enter the plate search.

**Schedule** reads just the nonempty object and layer addresses. By layer
visits objects in plate order at each height, or with **Path order** on
**Studio** in the order that Studio finds anew for each layer. By object exhausts each
object’s layers before starting the next. With Studio's algorithms the nozzle then
wipes, rises above all that is printed and goes to the next object, where the
heaters go back to the first layer and the cooling starts over. A single object
prints by layer, as in Studio. **Select routes** minimizes
the sum of internal XY gaps and straight exit-to-entry distances between
consecutive visits. It uses dynamic programming over the fixed schedule,
with at most 64 transitions per adjacent pair. The first approach and
final parking move are excluded. The search is exact over the retained
candidates. On ties it prefers earlier indices, keeping the baseline if it
costs the same. A visit can have longer internal gaps if the surrounding
links save more. Inspect the chosen visit to see this trade-off, cumulative
cost and the plate saving. Wipe, lift and retraction decisions still happen
downstream. Actual travel and print time can increase. None of the routing
policies check travel across open space or implement collision avoidance.

Changing XY placement or print sequence reuses local candidates. Translating
all instances together on the micrometre grid also reuses the selection.
The selector reads only the schedule, relative positions, endpoints and
costs. **Plate** combines the chosen order with geometry, layer heights and
absolute placements. Infill link checks receive just their layer's chosen
order and local geometry. **Scanlines** bypasses both new stages.

In Rust, `Branch::order` is the baseline. `Branch::route_candidates` and
`Plan::route_selection` expose the optional stages. Candidate indices are
zero-based. `PlacedPaths::order` is the actual order used for deposits.

**Deposits** places ordered strokes in integer micrometres on the plate.
Each gap records the two endpoints, the next deposit index and any
same-object, same-layer fill pair. Changing the transfer policy reuses these placed
deposits. **Planning → Travel → Profile** follows the selected tool and
filament. Built-in presets default to direct travel. **Always lift 0.4 mm**
is a separate preview override that clears the higher endpoint by 0.4 mm
on every XY gap and disables wiping and infill exceptions. Studio has no such
travel, so it gives the plate to the older algorithms.

With Studio's algorithms, **Travel moves** decides on retractions, wipes and lifts
as `GCode::travel_to()` does. The stages in the two lists below are for the older
ones.

**Reduce infill retraction** adds three per-object, per-layer stages.
Inspect the region geometry and rejection counts in **Slices**.

- **Internal regions** removes exposed faces found against the immediate
  neighbours on sides with top or bottom skins enabled. An opening with
  radius 10% of the outer line width filters thin slivers. The number of
  buried skin layers does not shrink the mask.
- **Infill crossings** considers directed moves between consecutive fill
  paths when sparse density is positive. Short links within a top pass
  have their own rule and stay out of these checks. The original straight
  move must stay in one internal region and avoid all region boundaries and
  wall centerlines. Even a vertex touch or a crossing through a seam gap
  disqualifies it. The check includes walls printed later.
- **Infill links** excludes moves below the ordinary retraction threshold.
  On longer moves, it keeps retraction if consecutive samples stay within
  one nominal inner wall width of a boundary for at least that threshold.
  Samples are half a threshold apart near boundaries and farther apart
  where clearance allows. There is no separate maximum length.

Changing the minimum travel reuses the masks and crossing checks. Moving
an instance reuses all three stages when its chosen local gaps stay the
same. Both direct travel and coordinated wipe/lift planning match the
directed links to the original placed gaps. Disabling retraction or
reduction, or forcing a fixed lift, omits the three stages.

With profile lifts or wiping active, the graph adds the following stages.

- **Retract gaps** decides from the original endpoints, the layer change
  rule, the XY threshold and the top and infill links. **Slices** shows
  both the direct top links and how many would otherwise meet the
  threshold. A wipe cannot change which gaps qualify.
- **Wipe paths** follows [Studio's perimeter direction](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp#L6728-L6740)
  on an uninterrupted wall loop. The deposit plan records each loop’s
  range independently of the retraction decisions. When the actual
  departure lies inside the first bead’s start cap, the wipe runs from
  that departure towards the second point and continues along the loop.
  Open strokes, mixed runs and larger seam gaps use the reverse path.
  For an open variable-width stroke the wipe stops at the last change of
  width or role. Two touching paths also keep separate extrusion boundaries,
  even without a travel move. A short stroke leaves more filament to retract
  while stationary. On monotonic top rows the wipe can continue across
  an earlier direct move to the preceding row of the same pass. Both
  deposits must cover the link between them. A retraction, gap fill,
  unsupported section or new pass stops the wipe.
- **Hop areas** follows [Studio's Auto lift mask](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L1171-L1194).
  The first layer has no mask. Each later layer subtracts the previous
  outline expanded by 30% of the process `line_width`, then shrinks and
  regrows the remainder by 10% of that width to remove thin slivers.
  At 0.42 mm these distances are 126 and 42 µm. Role widths, placement,
  wall count, density and speed edits reuse these object-local masks.
  Select **Hop areas** in the Slices graph to highlight them on a layer.
  With Studio's algorithms the card is **Overhangs under travels**.
- **Crossings** checks each same-layer retraction against the placed masks
  from the departure layer down through the preceding 0.4 mm. As in
  [Studio's travel planner](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp#L7506-L7555),
  it tests the original gap before wiping, [clipped to the distance needed
  to climb at 3°](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp#L7662-L7783).
  Wipe edits reuse this decision even if the new path gains or loses a crossing.
- **Transfers** starts each lift at the actual wipe endpoint. Normal
  lifts vertically. Slope rises along the travel direction, reaching
  clearance at 3° or earlier for a short crossing. Spiral rises through
  one turn, represented by 32 linear XYZ legs. If neither circle fits
  the rectangular bed it lifts vertically. Auto chooses a spiral for
  layer changes and for original gaps that cross a highlighted overhang.
  All other Auto lifts use a slope. Height limits apply at departure.
  Zero hop height disables lifting. A higher destination consumes part
  or all of the lift. The route lands at the next deposit.

**Travel** expands the routes into continuous XYZ motion. **Retraction**
assigns filament amounts to the reserved move ranges. Changing a positive
retraction amount or speed reuses XYZ routes. With neither wipe nor lift
enabled, the short graph chooses direct routes and applies retraction
rules afterward. The same rules serve both graphs.
There is no assumed starting position or final parking move.
`PrintPlan::segments()` yields each start and its directed move, including
destination, role, object, layer, extrusion width and height.

### Machine planning

`Planning::machine` contains three independent setting groups. Each stage
uses only its own settings and typed inputs. The preview defaults are
illustrative and have no association with a specific printer.

With the **Studio** path order, Studio decides on speeds, accelerations,
retractions and the slowdown for cooling: **Path speeds**, **Layer G-code** and
**Travel moves** have them. **Wall bands**, **Overhang beads**, **Overhangs**,
**Wipe limits**, **Exposed tops**, **Top moves** and **Slowdown** below then have
nothing to do. **Kinematics** solves the motion once, with the speeds after Studio's
cooling. It serves the views, the playback, the time that a short layer still
lacks and the checks before an export.
- **Extrusion** computes volume in mm³ as length × bead area ×
  extrusion multiplier (default 1.0). For ordinary supported lines, area
  equals pitch × layer height. For fitted internal solids, bottom rows
  and thin air bridges, the [fit](crates/slicer/src/fitted.rs) carries
  the nominal line and the original 10 nm grid spacing. Solid and bottom
  paths retain their original pass ID through joining. The selected order
  and the plate schedule associate each fit with the surviving segments.
  Slices shows the pitch on the row stage. Only volume, its independent
  replay and their dependents use the precise dimensions. Contact checks
  and motion still use the micrometre footprints. Bridges use the
  role-specific areas above.
  Travel deposits zero material. A separate output holds total volume
  and the largest single deposit. Compensated summation reduces sensitivity
  to the order in which the same deposits are visited.
- **Filament** divides these two volumes by the filament cross-sectional
  area (π × radius², default diameter 1.75 mm). It returns consumption
  totals for **Estimate** and a separate `FilamentMapping` for **G-code**.
  A diameter edit needs no pass over the moves to estimate consumption.
  Retracting and restoring the same filament consumes no additional material.
- **Speed** defaults to 45 mm/s for walls, 80 for sparse infill, 35 for skins
  and 150 for travel. An optional inner speed overrides the outer speed, and
  an optional speed of top surfaces that of solid infill. Either can also be
  **Flow limit**: as fast as the filament flows, like a 0 in Studio's presets.
  On layer zero of each object, the first-layer setting overrides all
  deposition speeds. A separate setting takes priority for bottom fill
  touching the bed, following the [Studio speed selection](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L7099-L7167).
  Zero in the optional controls restores the fallback.
  **Unsupported walls** imports `overhang_totally_speed` when the selected
  tool enables slowdown. The four partial speeds come from
  `overhang_1_4_speed` through `overhang_4_4_speed`. An enabled filament
  override replaces this group, including bridge speed and the enable
  switch. Job values take priority. Band speeds are absolute mm/s with
  zero meaning ordinary wall speed. Setting the unsupported limit to zero
  disables the speed policy. With all four bands zero, basic walls only
  receive a whole-move contact check. Classic overhang detection can still
  split walls for geometry.
- **Wall bands** runs per object and layer. It uses the nozzle diameter,
  simplified walls and the preceding layer's regions and nominal bead
  paths. With Classic walls, bridge generation and `detect_overhang_wall`,
  we also clip the original perimeter against the previous slice expanded
  by half a nozzle diameter. Projecting the result onto each simplified
  edge preserves short excursions. Intersecting those intervals with
  physical bead contact finds additional gaps. The preceding paths enter
  before subdivision to avoid a serial dependency through the stack.
- **Overhang beads** selects full overhangs after seam trimming and shows
  them in orange in Slices. The [bridge strand](crates/slicer/src/overhang/beads.rs)
  uses inner wall flow for thin bridges or a round strand for thick bridges.
  The emitted width, inspection and island contact checks share the same
  directed segments. The flow calculation retains the nominal thin width
  separately so the multiplier applies once. Feed edits reuse the geometry.
  See [Studio’s perimeter split](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PerimeterGenerator.cpp#L351-L424).
- **Overhangs** matches these directed segments and **Check islands**
  results to ordered moves. A straight crossing qualifies for bridge speed
  only with no underlying bead contact and two continuous landings of
  matching width. **Speed** interpolates partial rates
  and caps the result at ordinary wall speed. Rate edits within an enabled
  policy reuse local classification, order, the move mapping and extrusion.
  Placement reuses the local work. The flow limit
  (12 mm³/s by default) caps extrusion speed at maximum flow divided by
  effective bead area. Speed reads feature, first-layer flag, area and any
  mapped wall limits.
  Changing filament diameter alone leaves this projection unchanged.
- **Retraction** accounts for one withdrawal and one recovery per
  qualifying gap. The default is 0.8 mm each way at 30 mm/s
  for at least 2 mm of XY travel. Zero distance disables retraction.
  **Prime** sets another speed for the recovery.
  The imported X1C preset uses a 1 mm threshold. **Retract on layer change**
  in **Planning** also covers shorter layer transitions.
- **Wipe while retracting** splits the withdrawal into a configurable
  stationary percentage, coordinated negative E along the wipe path
  and a stationary finish. A full stroke uses 95% of the remaining budget.
  A zero wipe distance or 100% pre-retract omits the wipe. **Wipe limits**
  caps the feed before kinematics and cooling using both retraction speed
  and the controller E limit. Recovery restores exactly the original
  withdrawal. Wipes add no deposited volume or filament consumption.
  Complete perimeter, gap and thin-wall loops can wipe forward when
  their starting bead covers the seam. An open stroke wipes backward
  along its final extrusion run and any supported top links above.
- **Reduce infill retraction** applies the internal region, crossing and
  proximity checks above. The profile default comes from the process and
  filament. The On/Off override affects transfer planning only.
- Under **Process → Global → Speed → Feature acceleration**, set the default,
  first layer, outer and inner walls, top surface, sparse infill, travel,
  first-layer travel and short approaches to outer walls in mm/s². Zero
  disables the short approach rule or restores the fallback for a feature.
  An imported sparse percentage follows edits to the default. Zero default
  turns off this branch. The X1C controller profile requires a positive default.
- **Speed** reads the move indices of direct top links from **Transfers**.
  Each such move takes the lowest of the travel limit and the adjacent
  top row feeds, including their flow limits. Slowing top fill reuses
  transfer decisions. Each link contributes zero deposited volume.
- **Exposed tops** checks each top fill segment against its object's next
  layer in local coordinates. **Top moves** matches the exposed strokes to
  placed moves in either direction. A change to XY placement, routing or
  print sequence reuses the local checks. A segment with any exposed length
  gets the surface rate. Buried strokes use the default. X1C reader labels
  also use this classification when the top acceleration override is zero.
  **Acceleration** assigns a request to each XYZ move. A lift, traverse
  and descent share one travel request. Below the XY retraction threshold,
  a short approach to an outer wall can slow down. A short level connector
  between exposed top strokes keeps the lower acceleration of top and
  travel. This includes direct top links above the retraction threshold.
  First-layer rates take precedence. Editing a rate can reuse the paths,
  exposed indices, bead volumes and requested speeds.
- **Motion limits** projects the machine’s XYZ velocity and acceleration
  limits onto the unit direction of each segment. For example, on a diagonal
  that travels 3 mm in X and 4 mm in Y, an X limit of 60 mm/s permits a
  path speed of 100 mm/s, subject to the Y limit and material flow.
  The feature request can further reduce the projected acceleration.
- **Kinematics** combines those limits with flow-limited feed rates. A
  junction-deviation model estimates corner speeds. A backward pass limits
  speeds for upcoming stops, then a forward pass limits acceleration.
  Straight segments can carry speed through their shared endpoint. Reversals,
  the start, the end and filament-only commands require a stop. A short
  move has a triangular speed profile when its ramps meet before it reaches
  the feed ceiling. Longer moves can cruise at that ceiling.
- **Slowdown** appears when **Slow short layers** is on and the minimum layer
  time is positive. Each short layer gets a common extrusion speed scale. The
  solver leaves travel feeds alone and respects both the minimum print speed,
  or 1 mm/s without one, and any lower existing feed limit. A binary search
  uses a conservative duration bound, then the planner solves junctions and
  acceleration again. For a layer still short at the speed floor,
  `CoolingAtFloor::Dwell` plans a real stop and millisecond wait. X1 Carbon
  profiles select `CoolingAtFloor::Continue` to avoid holding a hot nozzle on
  the last deposit. Slices reports the number of short layers and the selected
  layer's time deficit. An unchanged feed projection reuses **Commands**.
- **Timing** sums modeled XYZ times, retraction and recovery, and cooling
  waits. In an X1 Carbon print with the **Studio** path order, the time of the
  print is Studio's own estimate of the finished listing, **Print time**, and
  **Timing** only runs on request. Heating, homing, initial positioning, startup purge, parking,
  extruder acceleration and firmware overhead are excluded. Material totals
  cover deposited paths and exclude the startup purge.
- **Estimate** combines the cached timing and filament totals in constant
  time. Headless callers can request `plan.timing` or `plan.filament`
  independently. A missing or zero filament diameter prevents linear E
  conversion but leaves timing and volumetric commands available.
- **Validation** checks visible mesh bounds, deposited bead extents and
  travel segments, including lifts, and the final park height. On a sequential plate, it also sweeps
  a square toolhead footprint against the bounding boxes of finished parts,
  including the descent to the next part. A finished part is as high as what was
  printed of it, and for the gantry as high as its model. The gantry spans the full bed.
  Bambu Studio's own rule is checked as well, but this one is stricter: the head reaches
  68 mm to each side with the presets of an X1 Carbon, also beside parts lower than the
  nozzle.
  Warnings are grouped by object, cause and obstacle.
  This model can flag empty space in concave parts and does not model
  the actual toolhead mesh, fixtures, or collisions during layer-by-layer
  printing. Warnings leave the preview available for inspection.

`Planning::profile` contains the resolved Cartesian motion limits, Z height
and clearance. The plate owns the XY dimensions and `plan_in_area` takes
the remaining `PrintArea` constraints. Validation keys the plate limits,
exclusion polygons and tool reach. Automatic brims read the exclusion polygons
and the one outline that bounds them: the area of the active tool, or else that
of the plate.

`report.machine.print` retains the geometric `PrintPlan`. Its move indices
also address extrusion, requested rates, directional limits and kinematics.
`report.machine.validation.warnings` contains object IDs and the first
affected move for each path diagnostic. `report.machine.steps()` interleaves
motion and signed filament-only commands in execution order. On a motion
step, `deposit.volume_mm3` is the deposited volume and `filament_mm` is the
resolved feed length. `rate.actual_mm_s` is the flow-limited request and `motion.feed_mm_s`
is the machine-limited feed ceiling used by the emitter. The modeled
entry, peak and exit speeds describe the estimated motion under that ceiling.
Supports remain outside the preview.

### Print jobs and G-code inspection

`Planning::job` separates thermal, fan, slowdown, lifecycle and firmware
settings. **Travel** indexes contiguous XYZ move ranges in execution order.
Each range includes the travel into that layer. By layer, objects at the
same height share an interval. By object, each object gets its own intervals
and first-layer settings. Empty visits produce no machine events.

**Thermal** consumes only the first-layer flags and temperature targets.
**Layer times** reduces the move stream once, including filament-only moves.
With the **Studio** path order it has only the time after the slowdown, and
Studio's cooling decides on the fan, as **Part fan** shows. A layer that takes longer
than the fan threshold gets the minimum there, also if the threshold is zero. So the
built-in materials have the same minimum and maximum. Otherwise
**Cooling** uses the nominal time to interpolate between maximum fan at the
minimum layer time and minimum fan at the fan threshold. A zero threshold
selects a constant maximum. The initial layer count and fan percentage take
precedence. Fan edits reuse the timing reduction. A cooling wait cannot
reduce the planned fan speed.

The X1 Carbon profile exposes **Auxiliary fan** and **Aux off for layers**
in Cooling when the machine provides channel P2 and the material supplies a
constant target and initial delay. Bambu PLA Basic requests 70% after one
layer. The inspector reports both fans for the current layer. The auxiliary
delay restarts per object in sequential mode. The typed job carries only
changes in fan target. Replay checks both the event and the state during
motion. A missing channel mapping or an incompatible dialect blocks a job
that requests auxiliary cooling. A material can also ramp the auxiliary fan up
over its first layers, as in Studio.

**Commands** preserves the execution order of either sequence. Deposits
carry volume in mm³. Retract and recovery distances are linear filament
lengths. **Lifecycle** uses only the first and last coordinates and its
own settings. **Print job** wraps the shared command body with ordered
`JobEvent` records at XYZ move boundaries. At startup it waits for positive
bed and nozzle targets, sets the fan, homes, positions at the first path
and primes in place. Subsequent target changes are non-blocking. A cooling
wait precedes the next layer or shutdown. The generic ending lifts vertically,
finishes moves and disables the part fan, heaters and motors. A zero
prime volume or park lift skips that step. Empty plates have no events.

**G-code** consumes the job, linear E mapping and any binding flow limit.
Direct callers of `Firmware::emit` and `GcodeStyle::emit` pass the matching
`&SpeedSettings` as the last argument. Marlin and Klipper use absolute XYZ
and relative E. The Marlin listing includes `G21`, uses `M104` and `M140`
for target changes and shuts down each heater separately. Klipper uses
`SET_HEATER_TEMPERATURE` and `TURN_OFF_HEATERS`. The emitters assume one
active tool. Unsupported dialects, unavailable requested bed or fan features,
missing nozzle targets and lack of relative E support produce diagnostics
and an empty listing. The typed job and geometry remain inspectable.
Changing dialect or annotation style reuses the print job and updates the listing and its inspection.

The emitter converts deposition and startup prime volume to linear E with
the selected filament diameter. XYZ retains integer micrometre precision.
Deposition carries E rounding error between segments at six decimal places.
The emitter lowers the feed if the rounded E would exceed the material
flow limit, then rounds feed down to 0.001 mm/min. This final correction
is outside the motion time estimate. Retraction and recovery use exactly
opposite E distances. `Planning::gcode` selects plain or annotated output.

`report.gcode.as_str()` returns the text. `line`, `move_for_line`,
`line_for_move`, `event_for_line` and `line_for_event` use zero-based indices.
A filament-only recovery or retract maps to its following XYZ move. Machine
events have their own mapping, including events that span multiple lines.
The inspector displays one-based numbers and only lays out visible rows.

**Inspection only.** Generic homing, positioning, priming, cooling waits and
parking have no printer-specific safety certification. The generic listing
includes no vendor scripts or tool changes. The desktop app has no
printer controls. The comparison example can save an
[offline viewer copy](#independent-reader-check).

### G-code replay and checks

The desktop preview enables `Plan::with_replay()`. Headless callers can add it
before or after `with_procedures`. The inputs are the final listing and the
typed plan. No replay stage feeds the emitter or changes the print job.

- **Listing blocks** records byte ranges and text fingerprints. A new
  procedure invocation, job event or body starts a new block. Long runs
  split every 256 lines. The ranges share the published listing.
- **Parse G-code** parses blocks in parallel. Identical text shares a cache
  entry across source positions, jobs and firmware variants.
- **Replay** uses `Port::scan_items` in execution order. Each key includes
  the parsed block and incoming machine state. Subsequent blocks can be
  reused as soon as both inputs match. A change to shutdown leaves earlier
  blocks reusable. The trace index on these ports is a block ordinal.
- **Check flow** pairs spatial moves in replayed model blocks with the
  geometric plan. It recomputes bead volume independently from width,
  height, shape and material, checks displacements, axis velocities,
  travel E, positive deposition and cumulative filament error, and enforces
  the flow limit for both nominal and encoded volume. The encoded volume comes
  from the E of the text. With the **Studio** path order the paths bring volumes
  of their own. There the check compares the cross-section with the width and
  height, the volume with the cross-section times the length of the replayed
  line or arc, and the E of each line with that volume. It also works out from
  the settings of each object how wide and thick its bridges have to be. It
  looks at the modal feed of every wall over air: in our own orders against the
  limit of its class, in Studio's order against the most that the settings allow
  for the role and the overhang of its path. Studio may print slower.
  `overhang_walls` counts these walls, and the preview and the export need all of
  them checked. Its input excludes
  shutdown. `report.flow_audit()` exposes peaks and diagnostics.
- **Check travel** groups replayed moves between positive deposits. It
  checks the original gap decision, wipe direction, E velocity, wipe
  allocation, clearance, endpoint and exact recovery. With the **Studio** path
  order it also follows `GCode::needs_retraction()`. A way of at least the
  minimum travel without a retraction has to lead to a fill and not away from an
  outer wall. It needs **Reduce infill retraction** and a sparse infill, has to
  stay inside one internal area of the object on that layer, and may cross no
  wall nor follow one for long. Rows of a top surface that end within three line
  widths of each other are one path for Studio, so the ways between them need none
  of this. The listing rounds the ends of a way to a micrometre, so the check
  reports only what no rounding explains. `direct` counts all long ways without a
  retraction. Failures reach the preview and export checks.
  `report.transfer_audit()` exposes counts, including forward loop wipes, and
  issues when profile lifts or wipes are active.
- **Check limits** compares the parsed X1C `M201`, `M203`, `M204` and
  `M205` setup with the selected machine, checks E-only feeds and verifies
  the active `M204 S` on every model XYZ move. It counts spatial moves
  independently of the emitter's move index. `report.controller_audit()`
  exposes setup, change and move counts and errors. The preset's original
  XYZ maxima constrain overrides. The generic Marlin and Klipper listings
  omit the X1C setup and modal requests.
- **Check X1C** inspects the actual executable lines of the resolved
  0.4 mm X1 Carbon procedures. It checks that the leveling rectangle has
  the planned values and reaches every path of the first layer. It checks
  the leveling and full homing alternatives, Z trim for the selected
  surface, speed and flow resets, soft endstop save and restore, heater
  waits and purge handoff. It pairs each one-based `M73 L` update with a
  zero-based `M991 S0 P` notification.
  At shutdown it checks the first lift before XY, Z clearance and limits,
  capture termination, fans and heaters. `report.x1c_audit()` exposes the
  case counts and errors. Absence of the stage means the selected profile
  has no such check.
- **Check moves** includes the flow, controller and procedure diagnostics and compares replayed XYZ,
  feed and relative E to each planned
  deposit, travel, retract and prime, accounting for machine origin and
  output rounding. It checks startup homing and temperature waits, fan and
  heater targets, retained events, state changes across layer and snapshot
  procedures, and the transition to shutdown. It demands the lines that the
  printer needs around the layers, with every path order. For the X1 Carbon approach it
  checks the separate axis commands, clearance over the final purge Z,
  feeds and balanced retraction. It verifies the X1C display commands against
  the planned values and replayed move boundaries, including the first
  executable line and the final update after shutdown. This final comparison runs
  over the assembled job when its inputs change.

Open **Slices → G-code** and select any line. The inspector reconstructs
before and after state from the nearest cached block boundary. Positions,
distances and linear E use mm. Feed uses mm/min, temperatures are commanded
°C targets and the four fan values are PWM channels 0 through 3. A question
mark indicates an unknown value. The issue arrows navigate to the first
occurrence of each grouped diagnostic, with definite errors first.

The standalone `gcode` crate accepts linear motion, [XY arcs with I/J centre
offsets](https://marlinfw.org/docs/gcode/G002-G003.html) including Z lifts,
axis modes, homing, G92 offsets, temperatures, fans, tools and common
synchronisation commands. It distinguishes [Marlin extrusion mode
resets](https://marlinfw.org/docs/gcode/M083.html) from [Klipper move
semantics](https://github.com/Klipper3d/klipper/blob/master/klippy/extras/gcode_move.py#L132-L190).
Unrecognised commands preserve their original line and leave tracked values
unchanged. Replay reads firmware conditionals in file order. **Check X1C**
separately considers both values of the leveling, extrusion calibration,
calibration success and shutdown recording flags. Each flag holds its value
throughout a procedure. Its restricted parser reports unbalanced or unknown
conditions. It cannot predict sensor readings, firmware effects or AMS behavior.
Unknown effects
are reported separately from malformed commands or proven mismatches.
A clean comparison cannot establish that the printer will follow this path.

`report.checks()` provides the counts, grouped issues and blocked flag.
`report.instruction(line)` and `report.line_state(line)` use zero-based lines.
An empty plate has no commands to check. Blocked emission keeps the original
diagnostics and has no line states.

### X1 Carbon composition

With the **Studio** path order **Print time** estimates the finished listing as
Studio does, with the printer's procedures, and sets the `M73 P… R…` marks.
Any change of the listing runs it again. It is the only time of the print: the
main panel, **Estimate** and the plate archive have it, too.

With the other path orders **Progress** schedules `M73 P… R…` from the final
motion times, including slowdown, wipes, filament-only retractions and primes,
and cooling waits.
The estimate excludes heating, leveling and other printer procedures.
The first executable line reports 0% and the model time rounded up to
whole minutes. At move boundaries the emitter sends a new pair only when
the whole percent or remaining minute changes. It reserves 100% and zero
minutes for a single `M73 P100 R0` after machine shutdown. The existing
`M73 L` and `M991` layer notifications stay in the layer-change template.

`report.x1c_progress()` returns the schedule in print order.
`Gcode::line_for_progress` and `Gcode::progress_for_line` link each update
to its listing line. Edits to templates, filament diameter or text style
can reuse the schedule. The generic Marlin and Klipper pipelines omit it.

**Viewer tags** adds reader comments to the composed X1C listing before
replay. Each nonempty layer run starts with `CHANGE_LAYER`, `Z_HEIGHT` and
`LAYER_HEIGHT`. Its first deposit determines the plane even when the first
motion is a lift. `FEATURE` and `LINE_WIDTH` track subsequent changes. Both
bridge types use the viewer's Bridge role. The inspector retains separate
internal and external geometry. `report.x1c_viewer_tags()` exposes counts
and maximum model height. A speed, acceleration or procedure edit can
reuse all tags while the same paths and layer boundaries are active.
With the **Studio** path order the stage adds nothing, since Studio's own layer
G-code has these comments. It only counts the layers, labels, widths and arcs in
the finished listing.

Select **Bambu Lab X1 Carbon**, then **Process → Global → Job → Firmware → Profile**. In
**Slices → G-code**, click a green line to inspect its state and choose
**Template source ›** to open the template at the original line. The inspector follows the printed
layer and object for that occurrence. Blue lines select retained machine
events. **Marlin** and **Klipper** select the generic alternatives.

**Hook order** schedules calls at XYZ move boundaries. **Printer lines** has what
Bambu Studio writes around the layers because of the printer: the exhaust fan,
the spaghetti detector, the power loss recovery and the scan of the first layer.
They are the same with every **Path order**. **Compose** merges both with the
machine events, retaining references to the original event
indices. The following order applies to a nonempty, single-filament job.

1. Run machine startup and active filament startup. These replace generic
   startup heating, homing and priming. Restore millimetres, absolute XYZ and
   relative E, then apply the initial fan setting and position at the start
   of the first path. The exhaust fan and the spaghetti detector (`M981 S1`)
   start there as well.
2. Run the layer-change hook before each nonempty run, including its initial
   travel and any filament-only commands. A printer's
   `before_layer_change_gcode` comes before it. At the first layer above the bed
   the printer turns on its power loss recovery (`M1003 S1`) and, if the profile
   asks for it, scans the first layer (`M976 S1 P1`). By object, each object has
   its own. Keep fan changes, subsequent
   temperature targets and cooling waits. **Time-lapse** is on by default, as
   Studio always writes this hook. The printer skips it unless it records the
   print, which you choose when you start it. The hook follows each completed
   run and any cooling wait, before the next run's controls. The final run gets
   a snapshot too. With the **Studio** path order the hook comes before the
   paths of each layer, as in Studio, so the picture shows the layers below.
3. Close the recovery, stop the fans and close the detector. Then run filament
   shutdown followed by machine shutdown. These replace all
   generic shutdown events. Pause and sample reload hooks remain unscheduled.

The startup and shutdown order follows Bambu Studio's
[filament startup](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L3000-L3029)
and [shutdown](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L3367-L3385)
sequence. Replay interprets the supported commands within these procedures.
Time, material and collision estimates still cover the planned job only.
It does not plan an AMS swap or a wipe tower. Keep preview files offline.

Headless clients attach `resolved.procedures` with `Plan::with_procedures`.
The registry chooses `FirmwarePolicy::X1Carbon` for the supported model
unless `job.overrides.dialect` selects generic output. Set
`job.overrides.time_lapse` to `Some(false)` before resolving the job to leave
out the pictures. Inspect the ports in
`plan.composition`, use `gcode.procedure_for_line` for the call and byte
offset, or use `report.procedure_source` for the hook and zero-based source
line. The direct `Firmware::emit` API always emits the generic job.

### Inspecting vendor procedures

Select a printer with local procedures, such as a Bambu X1 Carbon or H2C,
then slice a model and scroll to the bottom of **Slices → Pipeline**.
The arrows beside the procedure name switch between printer, process and
active filament templates. The graph shows the selected procedure's real
**Compile**, **Bind**, **Project** and **Expand** stages with their cache
outcomes. Select a stage or procedure name to inspect it. Built-in profiles
with no templates keep the original graph.

**Source** shows the original procedure. **Inputs** lists its dependencies,
types, values, access patterns and origins, including job overrides.
**Output** and **Trace** show successful expansions, branch choices, reads
and array index fallbacks. **Issues** lists errors for blocked procedures.
Select an output line, input, trace or diagnostic row to jump to its
source line. Long lines wrap within the panel.
The inspector compares inputs against the previous published preview.
Changing the selection or browsing the text uses existing results.

**Print facts** measures deposited paths, excluding travel and lifts.
First-layer bounds include bead width and machine origin. The X1 Carbon
also shows leveling bounds. Following [Studio's projection](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L1834-L1852),
the `first_layer_print_min`, `first_layer_print_max` and `first_layer_print_size`
placeholders cover the first layer's outlines with their brims and the full
XY projections of all visible models. A flared hull and first-layer
compensation can make the first layer narrower than the models above it.
Layer changes and time-lapse procedures use the nonempty print runs in
execution order. `layer_num` is the zero-based run index and `layer_z` the
physical deposition height. `total_layer_count` counts the layers of the
objects as Studio does. It includes those above the first contour on which
nothing is printed, so the last run can be number 123 of 125. When printing
by object, select the object and physical layer to inspect its occurrence.
Other procedures get one independent preview. For a single-filament job,
**change_filament_gcode** shows a labeled sample reload of the active slot
at the end of the first printed layer. The sample uses the final deposited
position in machine coordinates, the nozzle target for that layer and the
effective retraction settings. Both slots are the same, so the four
colour-change purge lengths are zero. Only this procedure sees the reload
inputs. No filament change is scheduled.

On Bambu printers without a custom path, the sample supplies
[Bambu Studio's fallback waypoints](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L159-L169)
for the X1 Carbon template's second-change branch. The preview does no
collision checking or AMS planning. The time-lapse preview defaults to
[traditional mode](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/PrintConfig.cpp#L5831-L5846).
Filament startup reads printer and material filtration flags and converts
the exhaust fan percentage to the [0–255 control value](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L2903-L2908).

The adapter exposes effective temperatures, speeds, layer settings, material
properties and tool assignments. It follows the [Bambu filament map convention](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L3536-L3539)
with one-based tool numbers and zero-based filament slots. Missing per-tool
values keep their indices. A reference to a known entry can succeed even
when another entry is missing. Unsupported variables, missing bed surface,
purge policy, nozzle groups or wipe tower data produce diagnostics when
referenced. Unresolved templates cannot contribute partial commands.

For X1 Carbon startup, the adapter selects the standard-flow acceleration
entries for the active tool. It derives [outer-wall flow](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L484-L504)
from nominal bead width, layer height and wall speed, capped at the material
flow limit. The [purge inputs](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/GCode.cpp#L7873-L7888)
use the selected filament variant. A zero purge speed selects the effective
filament flow limit. A zero purge temperature selects the upper nozzle
temperature. Missing inputs remain visible as diagnostics.

Of the procedures, only scheduled expansions feed **Compose**. A missing, ambiguous or failed
required hook blocks the whole vendor listing and reports the affected
procedure. Other previews, geometry, **Print job** and **Commands** remain
available. An unscheduled edit can rerun its own preview without invalidating
composition. Time-lapse toggles reuse existing layer expansions.

The X1 Carbon policy replaces generic positioning with a transfer from the
purge line. It retracts, raises Z to the first path height plus **X1C approach
lift** (0.20 mm by default), travels in XY, lowers Z and restores the
retraction. A zero retraction length skips both E moves. XY and Z feeds
respect their respective velocity limits. A lift outside build height
blocks composition. Changing this clearance reuses the entire **Print job**.
With the **Studio** path order the way to the first path is Studio's own. It
lifts by the Z hop of the profile, whatever the approach lift is.

### Standalone G-code templates

`gcode-template` expands text in memory using explicit caller inputs.
Firmware commands, including firmware-side conditionals, are opaque text.
Successful expansion says nothing about whether a command is safe for a printer.

```rust
use gcode_template::{Context, Dialect, EvalOptions, Template};

let template = Template::compile("M104 S{temp[1]}", Dialect::BambuStudio)?;
let mut ctx = Context::default();
ctx.set_array("temp", [210, 230])?;
let bound = template.bind(&ctx.schema())?;
let inputs = bound.project(&ctx)?;
let options = EvalOptions { trace: true, ..Default::default() };
let key = slicer::Fingerprint::of(&(&inputs, options));
let result = inputs.evaluate_with(options)?;
assert_eq!(result.output, "M104 S230");
let mapping = result.trace.as_ref().unwrap().mapping_at(6).unwrap();
assert_eq!(&template.source()[mapping.source.range()], "{temp[1]}");
```

1. **Compile** once per source, dialect and language version. A scanner skips
   literal runs, and a Pratt parser builds an indexed AST with UTF-8 byte
   spans. A cheap clone shares the source, nodes and compiled regexes.
   `dependencies()` lists distinct names and access forms in every branch.
2. **Bind** once per relevant schema. This checks names and scalar versus
   array access. An exact `[temp_1]` key takes precedence over entry 1 of
   `temp`. Rebind after a name or type change. Operators check operand
   types during evaluation.
3. **Project** an immutable snapshot before the expansion cache lookup.
   The graph fingerprints the projection and evaluation options as above.
   Constant indices select one value. Implicit array reads select the active
   filament unless the procedure can change it. Computed indices such as
   `temp[tool]` include the entire array and dependencies of the index.
   The key omits unrelated settings and profile identity. Hashes are local
   to the running process.
4. **Evaluate** on a cache miss. Each worker can reuse an `EvalScratch`.
   Optional tracing records reads, requested and effective indices, branch
   decisions and mappings from output bytes to source ranges. A diagnostic
   carries a code and source span. Failed evaluations return no partial text.

The supported subset follows [Bambu Studio's placeholder grammar](https://github.com/bambulab/BambuStudio/blob/master/src/libslic3r/PlaceholderParser.cpp#L1146-L1316).
It includes square-bracket placeholders, expressions, ternaries, nested
`if` / `elsif` / `else` / `endif`, numeric and formatting functions,
and whole-string matches using Rust regex syntax. The evaluator visits both
arms in source order. Unselected arms can still read inputs, change state or
raise diagnostics. An out-of-range array index falls back to entry zero.
A missing value at a valid index produces a diagnostic.
Negative legacy indices are errors. Whole numbers are `i32` and wrap around,
as in Studio. Others are finite `f64` with six significant digits by default.

Clock fields are caller inputs. `filament_change` updates local state.
Templates using `random` require an explicit seed. Each evaluation creates
one `rand::rngs::SmallRng` and returns a fresh `next_seed` for the next hook.
Replaying the same inputs is deterministic within a build. Sequences can
differ across platforms, library versions and vendor runtimes.
Compilation limits include 1 MiB of source, 100,000 nodes, 64 levels of
nesting and 64 patterns. Default evaluation limits are 200,000 steps,
4 MiB of output and 8 MiB of cumulative string values.

### Reuse and preview budgets

Each stage’s cache key hashes its Rust type, algorithm version, effective
settings and input content. Infill consumes the remaining area’s fingerprint,
so changing wall count only invalidates clipping if that area changes.
A mesh edit that moves the X centre shifts the grid for vertical lines
only. A placement edit leaves the grid unchanged. Editing the turn limit
reuses the clips and both insets. A wall simplification change can
invalidate connections independently of clipping. With turns disabled,
only the clips feed **Connect infill**. XY translation affects assembly and
travel. Separate instances with identical inputs
can share work. The Rayon pool evaluates independent objects and layers in
parallel. After a burst of edits the app waits 120 ms before starting a new
request. An in-progress stage finishes for reuse, and only the latest
revision can replace the preview.

The process-local cache keeps multiple versions under an estimated 384 MiB
budget, evicting least recently used results. Set a different byte budget
with `Slicer::with_cache_budget(bytes)`. The active report retains its
own references. GPU buffers are shared by feature and geometry while live,
with XY placement supplied separately. Preview uploads run on a worker in
chunks of at most 8 MiB. If the combined preview and inspector geometry
would exceed 1 GiB, the summary reports how many top layers were omitted.
Layer inspection has priority. Move playback and metric coloring are available
when the complete ordered preview fits the remaining GPU budget. Changing
color modes and scrubbing reuse the uploaded buffers. The GPU stores
ordered coordinates separately from a four-byte set of color values per
move. Speed and acceleration edits only update the color buffer. Clearance,
filament diameter and retraction speed edits reuse both buffers. For one
filament the area cancels when dividing each feed length by the maximum.
The GPU uses that same ratio of volumes while the legend and selected move
display the updated lengths in millimetres.

### Layer evaluation

Mesh cutting is one batch per object. It returns independently fingerprinted
contours on a `LayerSchedule` of layer tops in integer micrometres. A
`LayerPort<T>` represents a single node in the graph. Each requested
`(node, LayerId)` has one result in the evaluation, even when several
downstream stages need it. `LayerId` is zero-based in Rust and displayed
as a one-based layer number in the inspector.

```rust
let branch = &plan.branches[0];
let one = branch.infill.at(slicer::LayerId(42));
let run = slicer.engine.evaluate(&one, &superseded)?;
let stats = run.stats(&branch.infill.node);
```

With the defaults this request cuts the object if needed, normalizes layers
40–46, then computes walls, masks, areas and sparse infill for layer 43.
It skips the solid line generators, other objects and plate assembly.
The defaults of the library are those of our older algorithms. With the
**Studio** path order `branch.infill` is a selection of **Deposited paths**, which
comes after **Print order**, so the same request needs the whole plate.
Use `.range(40..46)` for a
half-open range or `.all()` for an ordered `LayerStack<T>`. The app requests
the whole plate for interactive scrubbing.

`get_optional(LayerId(0))` requests just the first layer and returns
`None` for an empty schedule. **Plate layout** combines that region from
each object with the shared XY placements. A cold layout request still
cuts each mesh in one batch, then normalizes only the contact layer. Where slices
are closed, **Bottom repair** also reads the closed slices of all layers.
It skips walls, infill, ordering and motion.

- `map` runs a typed stage. `map_first` selects a separate stage configuration
  for the first layer of the schedule. Only the chosen configuration enters the key for each layer.
  `select` exposes one output. `derive` projects a smaller key from a layer.
  `zip` pairs inputs with matching physical schedules. `only` leaves out layers
  at the ends of a schedule, and the others keep their ids. `padded` puts empty
  ones in their place again.
- `scan` carries a typed state between adjacent layers. A late request
  evaluates the preceding states in order, while other objects remain
  independent. Only the current input and incoming state enter each key.
  A change can rejoin a cached suffix when those inputs agree again.
  Bridge expansion carries internal footprints and air-bridge banks
  that used sparse material within reach of a round strand. A bridge angle
  edit reuses the candidates and guides. It can change a footprint and
  thus the incoming state of nearby layers.
- The cache key includes only the content and settings a stage consumes.
  `context` makes inputs derived from the schedule explicit. For example,
  infill takes the X or Y direction. A uniform 500-layer block can reuse one
  region calculation and one wall calculation. On its interior layers only
  two directions of sparse infill need to be calculated.
- `window(-2..=3, Boundary::Empty)` reads two layers below through three
  above, representing missing neighbours with `None`. `RequireFull` rejects
  incomplete windows. `WindowSpec::inputs` and `affected` describe the
  forward and reverse ranges. Changes propagate through output fingerprints,
  so unchanged geometry can stop recomputation within that range.

## Mesh cutting

The FDM graph uses `mesh::slice_mesh_in_frame` on each object. The simpler
`mesh::slice_plate(&plate, &SliceSettings { layer_height: 0.2, first_layer_height: 0.2 })`
cuts every visible object at the middle of each layer and returns, per
layer, closed contours in world XY: outer loops counter-clockwise, holes
clockwise.

`mesh::studio` ports the import and the slicer of Bambu Studio
v02.09.02.62 up to `make_loops`. `parse_stl` reads and repairs a file like
Studio: it connects edges with equal vertices, then joins open edges that
are about as far apart as the shortest edge, drops degenerate and
unconnected facets, turns facets that disagree with their neighbours and
turns the whole mesh if its volume is negative. Holes stay open. Voids and
bodies are not told apart, so a part keeps its winding relative to the
others. Facets with a NaN coordinate are dropped. Files with an infinite
one are rejected. A `Mesh` keeps the connectivity it was imported with.
Meshes built in memory pass through the same repair.

`slice_mesh_in_frame` returns Studio's loops in ticks of 10 nm, with its
order, starts and all intermediate points, before any union. It cuts around
the truncated centre of the part, connects lines over shared edges and
vertices, then joins open chains whose ends coincide, or are less than 2 mm
apart. Studio cuts facets in parallel, so its loop order can vary between
runs. The port takes the facets in order. Chains that remain open are kept
as open polylines and counted. `PlaneSide::Below` is Studio's rule for
vertices on the plane. `Above` and `Solid` are ours.

The contours in millimetres leave out points within 1.5 ticks of the
outline (Douglas-Peucker). At most 200,000 layers are made;
`slice_plate_with` takes a cancel flag. The Benchy slices into 240 layers,
758 contours, 0 open loops in about 140 ms.

To compare the port with Studio's own code, build the
[oracle](crates/mesh/oracle/build.sh) against a Studio checkout and run
[`compare.sh`](crates/mesh/oracle/compare.sh) on any STL files. `golden.sh`
updates the results that the tests expect.

## How the viewport is drawn

No CPU rasterizer and no texture uploads. GPUI 0.3 can composite a platform
view (`gpui::NativeView`) under its own content on macOS. The app attaches an
empty `NSView`, creates a wgpu surface on it (wgpu adds a `CAMetalLayer`), and
presents swapchain images straight to that layer. GPUI draws the panels; the
window server composites the Metal layer in the viewport's rectangle.

A transparent GPUI element with `.occlude()` sits over the native view, so all
mouse input (orbit, pan, wheel/pinch zoom, click-to-pick) stays in GPUI. The
viewport only re-renders when the camera, the scene or its pixel size changes
(`revision` counter in the app).

Other options looked at: `window.paint_surface` only accepts YCbCr 4:2:0
`CVPixelBuffer`s in gpui 0.3 (made for video), and `paint_image` means a CPU
round trip, which this project avoids.

## Run

```sh
cargo run -p app --bin slicer -- path/to/model.stl   # files on the command line are optional
```

For a proper macOS app identity (Dock icon, focus, permissions), wrap the
binary in a bundle and open that:

```sh
cargo build -p app && scripts/bundle-macos.sh && open "target/debug/Experimental Slicer.app"
```

Controls: left-drag orbit, right- or middle-drag pan, wheel or pinch zoom,
click an object to select it (click empty space to clear). Add files with
**Add STL** or by dropping `.stl` files on the window. Drag the sidebar's
edge to resize it; « or Shift+Tab hides it.

## Tests

```sh
cargo test --workspace
```

The [comparison with Bambu Studio](docs/studio-parity.md#check-it) is a program of
its own. It slices parts with both and compares the executable part of the
listings, byte for byte. [GitHub](docs/studio-parity.md#in-ci) runs it for each
pull request and each push to `master`, together with these tests.

```sh
cargo run --release -p plate-archive --example studio_parity -- --settings STUDIO_DEFINED
```

`cargo test -p slicer --test studio` needs no Studio. It compares small parts with
listings that Studio wrote, and checks [what the graph promises](#what-holds-today).

`cargo test -p gcode-template` covers synthetic expansions, dependency keys,
diagnostics, resource limits and generated inputs. Run
`cargo test -p profiles --test templates --test procedures -- --nocapture`
to compile the installed Bambu corpus, inspect available H2C and X1 Carbon
jobs and check cache reuse, machine-space bounds and per-object print order.
Set `SLICER_BBL_MANIFEST` to a local `BBL.json` outside the default macOS
installation. The corpus test skips when the default bundle is absent.
Set `SLICER_TEST_STL` to a local STL to exercise the installed printer
procedure previews with that model. The X1 Carbon check requires all eight
templates to expand, verifies source mappings and layer boundaries, and
switches between vendor, time-lapse and generic listings.
`cargo test -p slicer --test composition` exercises both print sequences,
cache reuse and failure handling without an installed bundle.

Run `cargo test -p gcode -p slicer --test replay` for line parsing, state,
round trips, deliberately broken procedures and cache convergence.
The installed-profile test also checks the X1 Carbon listing with and
without time-lapse. Run `cargo test -p slicer --test x1c` for independent
synthetic procedure faults, placement, both print orders and cache reuse.

### Comparing a reference slice

For a comparison of model motion and scheduled procedures, slice the same unscaled
STL in Bambu Studio with its X1 Carbon 0.4 mm, 0.20 mm Standard and PLA
Basic presets. Use a single filament, textured PEI and the same orientation.
Set the sparse infill to **Rectilinear** at 0°, which the example uses on our
side in place of the preset's grid. It leaves out the time-lapse hook.
Pass the plate G-code from the sliced 3MF and optional one-based layers
to the comparison example.

```sh
cargo run -p profiles --example compare_x1c -- 3DBenchy.stl plate_1.gcode 38 39 43 > comparison.json
```

Set `SLICER_COMPARE_GEOMETRY=1` to add a [per-layer footprint comparison](docs/benchy-x1c.md#deposited-geometry)
to that run. To compare two already sliced files without an STL, installed
profiles or a new slice, use the same example in listing mode.

```sh
cargo run -p profiles --example compare_x1c -- --listings ours.gcode plate_1.gcode 3 29 39 240 > coverage.json
```

Both files need the same plate placement, one filament, planar model
extrusion and matching layer tops. The reader uses the emitted `CHANGE_LAYER`,
`Z_HEIGHT`, `FEATURE` and `LINE_WIDTH` tags on both sides. Coordinates stay
in the plate frame. Different physical layer schedules fail the comparison.

- `geometry.layers` provides every layer's Z, combined footprint (`all`) and
  footprint by feature (`roles`). The optional one-based layer numbers select
  which entries also include `polygons_um` for inspection. Rings use integer
  XY pairs in micrometres with clockwise holes.
- `geometry.sum_absolute_errors` adds the magnitudes of differences on
  matching physical layers. `by_layer` includes incoming travel and retraction
  count at the destination layer. `by_layer_and_feature` compares extrusion
  distance and filament separately for each role before summing, so extra
  infill cannot cancel missing wall length.
- `geometry.totals` sums each area over layers. `iou` divides shared area by
  the union of both footprints. `only_ours_mm2` and `only_bambu_mm2` measure
  each side separately. `shared_different_roles_mm2` is the part of the shared
  footprint with no matching feature. Role areas can overlap.
- Each side reports moving deposits, path length, commanded filament,
  width range and length-weighted mean width. `filament_delta_mm` is ours
  minus Studio. Repeated passes count towards filament even where their
  nominal footprints coincide.

In STL mode the example resolves the installed profiles and writes JSON to stdout.
Set `SLICER_COMPARE_CACHE=1` for a warm run and a shutdown-only edit.
With narrow detection enabled this logs the narrow strokes, support
classification, solid continuity and seam stages. The transfer diagnostics
include the original retraction decisions, wipe paths and routes.
For aligned profiles this also logs cache statistics from visibility through
path ordering. `ours.routing` reports the baseline and selected XY totals,
the count of changed visits and the alternatives available on each visit.
These logs and fields describe our own algorithms: with the default order
of an imported process they need `SLICER_COMPARE_SHORTER=1`.
`gaps.wall_to_wall_xy_mm_by_layer` and `gaps.incoming_xy_mm_by_layer` record
the direct wall gaps and approaches from the previous layer in each listing.
The entries in `gaps` and `transfers_by_feature` also separate the straight
XY distance, negative-E motion, the change in straight distance after
wiping, vertical moves and the remaining travel beyond the straight path.
These add up to the original travel metric. `gaps.by_destination_layer`
records these components and retraction counts for the layer of the next
deposit, even if the lift began before the layer marker. Sum the absolute
differences by layer to see [how much travel cancels in the total](docs/benchy-x1c.md#sub-top-solids-supported-bridge-ends-and-top-wipes).
The imported process selects the **Studio** path order. Set
`SLICER_COMPARE_SHORTER=1` for **Shorter travel**. Where a setting needs our
older algorithms, `ours.routing.visits` gives the
contour points in local micrometres in visit order. These points select
the island sequence. The actual seams and extrusion endpoints determine
the distances in the listing.
`ours.aligned_seams` reports candidate and chain counts,
how often the chain search replaced the initial choice, and the number of
open wall loops. `SLICER_COMPARE_REAR_SEAM=1` selects Rear and
`SLICER_COMPARE_CLOSED_WALLS=1` sets the wall gap to zero independently.
Use `SLICER_COMPARE_RAW_WALLS=1` and `SLICER_COMPARE_SCANLINES=1` separately
or together to control the two geometry and routing choices.
`SLICER_COMPARE_RECTANGULAR=1` selects rectangular beads and
`SLICER_COMPARE_NO_OVERLAP=1` disables the profile overlap.
`SLICER_COMPARE_SEPARATE_INFILL=1` disables sparse turns for comparison.
Studio has no scanlines, rectangular beads, separate strokes or switch for
bridges, so these controls give the plate to our older algorithms.
The report includes clipped strokes, chains and turns in `ours.infill_connections`.
Its optional `fit` section compares original and printable segment counts
and checks that all free ends, widths and turn counts survive fitting.
`SLICER_COMPARE_NO_FOOT=1` disables first-layer compensation.
`SLICER_COMPARE_ABOVE=1` selects the original cutting rule.
`SLICER_COMPARE_NO_VERTICAL_SHELL=1` bypasses vertical shell reinforcement.
With it enabled, each layer in `support_checks` reports the mask area,
solid gain and sparse loss in mm².
`SLICER_COMPARE_NO_OVERHANG_SPEED=1` measures the effect of turning off
all overhang speed handling. `SLICER_COMPARE_WHOLE_WALLS=1` instead
retains the whole-move check and omits partial bands and splits.
`wall_resolution` checks the added points against their original chords. With the
**Studio** path order it says `not measured`.
`wall_limits` lists the zero-based model deposit ordinal, support class
or degree in thousandths and requested mm/s before motion limits.
`SLICER_COMPARE_NO_BRIDGES=1` disables bridge detection and
`SLICER_COMPARE_BRIDGE_X=1` forces horizontal spans. The report
includes the largest measured wall deviation, the purge-to-model moves,
first-layer feed ranges by feature and `physical_checks` for the emitted body.
`procedures` compares the executable startup, filament, layer notification
and shutdown commands in order, ignoring whitespace, comments and inserted
Studio time estimates. `procedure_checks` summarizes the X1C branch checks.
`deposition_fan_pwm` records part and auxiliary fan changes as observed at
moving deposits. `cooling` lists the target, speed floor, residual waits
and shortfall per affected model layer.
`controller_setup`, `acceleration_changes` and `moves_by_acceleration`
show setup commands, modal changes and per-feature rates for both listings.
`controller_checks` summarizes independent verification of the local listing.
`bridge_checks` measures mask areas and reports the direction and landing
adjustments on each bridge layer. `bridge_landings` independently measures
the gaps on the single model's planned endpoints. The example fails if
its endpoint counts disagree with **Check spans**. Contact here means
overlap in XY.
`support_checks` records welded mesh diagnostics, per-layer island checks,
solid chains, vertical chains and floating edges. Compare
`solid_before_connections` with `solid_after_connections` to isolate the
continuity stage. `solid_chains` counts paths after seam trimming.
The offline controls
`SLICER_COMPARE_PARTIAL_VERTICAL_SHELL=1`, `SLICER_COMPARE_NO_NARROW=1`
and `SLICER_COMPARE_NO_FLOATING=1` isolate each policy. Coordinates of
omitted details and detached paths are in local micrometres. To check the commanded footprints independently with Shapely,
run the following against the same local slice and its comparison JSON. The
`--plan` checks here and below read slices made with `SLICER_COMPARE_SHORTER=1`.

```sh
uv run scripts/check-x1c-islands.py target/boat.preview.gcode.3mf --plan comparison.json
uv run scripts/check-x1c-islands.py plate_1.gcode --layers > studio-islands.json
```

The script accepts tagged, single-filament X1C listings or sliced 3MFs.
To check a routing-only change, add `--same-deposits previous.gcode`.
This compares every layer's XY strokes by role, width and multiplicity.
It preserves wall direction and permits reversed fill strokes. The
comparison omits travel, feed rates and E amounts.
It exits unsuccessfully on a plan discrepancy, a detached group or a
reach greater than 3 mm. It samples each wall at up to 0.08 mm intervals
to detect gaps within moves. The 1.5 µm contact allowance covers integer
rounding of both paths. With `--plan` it checks wall feature tags, counts,
interpolated rates, actual feed and both landings of every straight span.
See the [measured comparison](docs/benchy-x1c.md#partial-wall-support).
The reference run omits `--plan` because its
paths and layer groups differ. The reader cannot find missing STL regions
from the emitted listing alone.

The comparison example counts movement using the two listings.
It uses our source maps and Bambu Studio's `CHANGE_LAYER` and `FEATURE`
comments. Positive E on a moving path counts as deposition. Travel includes
non-depositing wipes and Z lifts between the first and last deposits.
`gaps.under_1_mm` selects gaps by direct XY separation and reports both
the straight and travelled distances. Compare `ours.viewer.runs_by_start_feature`
with `bambu.runs_by_start_feature` for uninterrupted extrusion runs grouped
by their initial feature tag. A speed or tag change alone does not split a run.
Consecutive negative E commands count as one retraction until E advances.
Inspect unknown opcodes, invalid lines and unresolved lengths before using
the totals. The reference header includes the slicer's own estimates,
which have different accounting boundaries. See the [Benchy comparison](docs/benchy-x1c.md).

### Local X1 Carbon G-code export

Select **Bambu Lab X1 Carbon 0.4 nozzle**, **0.20mm Standard @BBL X1C**,
**Bambu PLA Basic @BBL X1C** and **Textured PEI Plate**. Use one grounded
object with the stock settings and no object overrides. **Time-lapse** can be
on or off.
Slice it, then use **Preview → Slices → Export X1C G-code…** and choose a
new `.gcode` name. The app checks that the result still matches the
displayed slice before saving. To center and slice an upright STL from
the command line, use the same local Bambu Studio profiles on macOS or
set `SLICER_BBL_MANIFEST` to the installed `BBL.json`. The app uses
`SLICER_PROFILE_PATH` for custom profile locations.

```sh
cargo run --locked -p plate-archive -- --shorter --export-x1c 3DBenchy.stl target/boat.gcode
```

`--shorter` stands for **Path order → Shorter travel**. Without it the paths
are Studio's own. `--no-time-lapse` leaves out the pictures. Lines of bridges
that end without support below [do not block the export](docs/studio-parity.md#safety-checks).
The app and the command line warn of them, as the Benchy has some with Studio's
paths.

To compare the desktop save code with these exact bytes, use absolute paths
for both inputs. This test exercises profile selection, replay, saving and
stale preview rejection. It bypasses the native file chooser.

```sh
SLICER_TEST_SHORTER=1 SLICER_TEST_STL="$PWD/3DBenchy.stl" \
  SLICER_TEST_EXPECTED_GCODE="$PWD/target/boat.gcode" \
  cargo test --locked -p app installed_x1c_selection_exports_only_the_current_preview
```

The supported slice uses 0.20 mm layers, two classic walls, five top and
three bottom layers, 15% infill with **Max infill turn** at **Auto**, 220 °C
nozzle,
55 °C bed and a 21 mm³/s flow ceiling. The single-filament export requires
the reviewed 0.4 mm Auto lift, 2 mm wipe and 0% pre-retract. It generates no
supports. The infill is the profile's grid at 45°, or rectilinear at 0°, which
**Shorter travel** always has. The CLI reports why a job failed
and refuses existing files, preview filenames and unsupported profiles.
The export accepts only the settings that were reviewed for it: a print by layer,
aligned seams, full vertical shells with both detectors, and bridges as the preset
has them. It also refuses if a diagnostic of the printer, process or material names
a value that Studio would print with and we do not, such as supports.

Desktop slicing and the CLI's `plate_archive::export_x1c` both use
`plate_archive::slice_preview`. A single evaluation produces the report
and the export decision. In **Slices**, follow **X1C profile**, **Check
preview**, **Bed check**, **Coverage**, **Vendor policy** and **Instructions**
to **Eligibility**. Select a blocked card to inspect the reason. The preview
remains available even when export is blocked. The checks cover the
compensated envelope, shell coverage, landings, layer contact, longest
unsupported runs and scheduled vendor procedures. **Control words** and
**Hook lines** cache the listing projections used by these checks.

**X1C file** wraps the approved commands in reader metadata and verifies
that every executable line survives unchanged. The desktop retains this
immutable file with the displayed preview and checks its generation and
listing fingerprint before saving. `LocalGcode::save` writes and reopens
a temporary file before publishing without replacement.

**Experimental export.** The [offline checks](docs/benchy-x1c.md#local-g-code-export)
cover Studio import, the known viewer timing discrepancy, opaque firmware
commands and the tested span limits. In [earlier physical tests](docs/benchy-x1c.md#x1c-progress-reporting),
the X1C produced a good 20 × 20 × 5 mm block but reported a failure after
parking. A subsequent 3DBenchy print finished at 100% with no alerts in
the final telemetry.

The `.preview.gcode` and `.preview.gcode.3mf` outputs are diagnostic
artifacts. Do not use them for printing.

### Independent reader check

The comparison example reads the local listing a second time using only
its comments to find layers and deposition roles. Totals, bounds, layer
metrics, travel and retractions must agree with the source map. The
`viewer` JSON field contains the resulting feature totals.

Set `SLICER_COMPARE_PREVIEW` to a new name to write the exact replayed
listing under `target/x1c/inspection`. Use letters, digits, hyphens and
underscores. The example refuses to replace an existing file.
`Report::checked_x1c_preview()` requires complete, unchanged replay,
positive deposition, passing motion and procedure checks, closed contours
and no geometry warnings but those of bridges that end without support below.
Unknown vendor effects can still be present.
**Keep this diagnostic file offline. Do not send it to a printer.**

To cross-check the paths with [GCode Preview](https://github.com/xyz-tools/gcode-preview),
run these commands at the workspace root with a local Studio reference.

```sh
mkdir -p target
SLICER_COMPARE_SHORTER=1 SLICER_COMPARE_PREVIEW=boat \
  cargo run -p profiles --example compare_x1c -- \
  3DBenchy.stl plate_1.gcode > target/boat.json
npm install --prefix target/x1c/reader --ignore-scripts --no-audit --no-fund --save-exact \
  gcode-preview@3.0.0-alpha.7 three@0.185.0
node scripts/x1c-reader.mjs target/x1c/inspection/boat.preview.gcode \
  target/boat.json plate_1.gcode > target/boat.html
```

Open `target/boat.html` in a WebGL 2 browser. The page embeds both input
files and the reader and blocks network requests. Keep it local. It checks
the model's deposition count, path length, bounds, filament, retractions
and layer count, then compares every deposited segment endpoint with the
corresponding part of the full-file read. The full-file plane count also
includes startup extrusion. A successful read verifies the interpreted
paths. It cannot verify proprietary firmware behavior or printer acceptance.

For the standalone export above, check against the same comparison JSON.
The span check samples previous-layer contact at intervals up to 0.04 mm.
The retraction check tests the original gaps against the Auto lift masks
in the comparison JSON. It reconstructs forward and reverse wipes,
filament withdrawal and recovery, clearance from the wipe endpoint and
axis speeds. Separate ranges identify complete perimeters and variable-width
loops. The reader checks the printed roles, width, XYZ coordinates and
winding where the area of the printed loop resolves its direction.
It checks each skipped infill pair against its internal mask, closed
perimeters and emitted walls, including the duration of near-wall travel.
For top links it rebuilds adjacency from pass ranges and deposited strokes,
checks every declared index and verifies a single level move without
extrusion or retraction. It also checks the feed limit after layer one.

```sh
uv run scripts/check-x1c-islands.py target/boat.gcode --plan target/boat.json --spans
uv run scripts/check-x1c-retractions.py target/boat.gcode --plan target/boat.json
node scripts/x1c-reader.mjs target/boat.gcode target/boat.json plate_1.gcode > target/export.html
```

### Offline X1 Carbon plate inspection

The local writer takes one upright STL and a **new** preview filename.
It uses the installed Bambu Studio profile directory on macOS, or the
`BBL.json` path in `SLICER_BBL_MANIFEST`. The output is a mesh-free
inspection archive. **Keep it offline. Do not send it to a printer.**

```sh
cargo run -p plate-archive -- --shorter --no-time-lapse 3DBenchy.stl target/boat.preview.gcode.3mf
cargo run -p plate-archive -- --shorter --no-time-lapse --export-x1c 3DBenchy.stl target/boat-check.gcode
python3 scripts/check-x1c-plate.py target/boat.preview.gcode.3mf \
  studio-boat.gcode.3mf --listing target/x1c/inspection/boat.preview.gcode \
  --exported target/boat-check.gcode
```

The check knows only files without the time-lapse hook.

Use the listing from the independent reader check above and a sliced-only
Studio export of the same model with matching presets. The Python check uses
the standard library. The optional `--exported` argument verifies the raw
export against the embedded listing. It compares all 17 parts by name, verifies CRCs and the
G-code sidecars, checks the relationships, plate settings, images, layer
ranges, notifications and fan states, and compares the executable hooks.
It also compares the active Standard tool's lift and wipe settings.
It reports contact differences and the two procedure fingerprints.
The [comparison notes](docs/benchy-x1c.md#sliced-plate-inspection) give the
Studio CLI settings and the limits of this check.

`plate_archive::inspect` resolves a typed job and slices it on the supplied
`Slicer`. The current scope is one visible grounded object, X1 Carbon 0.4 mm,
0.20 mm Standard, textured PEI and Bambu PLA Basic. Strength, **Time-lapse**,
auxiliary fan and **Shorter travel** overrides are allowed with positive wall
and skin counts and auxiliary cooling off on the first layer. The infill has to
be one of the two that the export supports. **Plate layout** in Slices
shows the uncorrected contact bounds and area including islands and holes.
The reviewed profile requires full vertical shell reinforcement and both
detectors. The standalone export also checks the effective shell speed
of 200 mm/s. Wall bands are 0, 50, 30 and 10 mm/s, bridge speed is
50 mm/s and the unsupported wall limit is at most 10 mm/s.
The archive also checks compensated motion against the cutter exclusion
and reserves the front 14 mm of carriage travel for startup calibration.

**Shells** shows unbalanced edges and disconnected surfaces missed by the
section planes. **Check islands** compares each material region to the
local paths, groups overlapping beads and measures support from the layer
below. **Validation** links a warning to the first affected object and layer.
The X1C writer blocks these warnings even if a different region on the same
layer printed successfully. Only for ends of bridges without support below it
warns. Small omitted details on a single shell remain
visible in the inspector. See the [limits and control cases](docs/benchy-x1c.md#shells-and-layer-support)
for the thresholds and known gaps. These checks do not generate supports.

The library returns separate cache statistics for **Vendor policy**,
**Plate thumbnails** and **Pack plate**. A colour change reuses the listing
and procedure checks. A wall change can reuse the contact and all five
images. The archive uses the exact replayed bytes. It has the time of
**Estimate** in whole seconds, and says whether the paths of the model have
arcs. Its writer reopens every ZIP part for comparison, checks a temporary file
on disk and publishes it without overwriting an existing file. There is no
printer connection.

### Template benchmarks and pipeline tests

Run `cargo bench -p gcode-template --bench parse` to measure templates/s,
MiB/s and µs/template for four synthetic workloads. The timer includes
scanning, AST creation, dependency discovery, regex compilation and drop.
It excludes source construction, binding, projection and rendering. Repeat
on the same machine and toolchain when comparing parser changes.

`crates/pipeline/tests/layers.rs` checks indexed requests, overlapping ranges,
window dependencies and schedule validation. `crates/slicer/tests/flow.rs`
checks repeated layers, a single changed cross-section, object edits,
copies, placement changes, holes, disconnected parts and open surfaces.
`crates/slicer/tests/skins.rs` checks skin depths, intersections, thin
parts, gaps, one-layer edits, per-object overrides and cache reuse.
The files in `crates/slicer/tests` are mostly about our older algorithms, and
`crates/slicer/tests/studio.rs` with its directory about Studio's.
`crates/slicer/tests/planning.rs` covers seam selection, path order, visits,
travel continuity and the cache boundaries of planning edits.
`crates/slicer/tests/machine.rs` checks material units, flow caps, the
resolved command order, retraction thresholds, time and cache reuse.
`crates/slicer/tests/profile.rs` checks profile edits, validation independence,
build volume, lifted travel, sequential clearance and motion continuity.
The kinematics unit tests cover analytical move times and junction speeds.
`crates/profiles/tests` exercises synthetic bundles, compatibility, overrides,
selective recomputation, tool reach and warm returns. With both machine
profiles installed, it also checks X1 Carbon and H2C using the local Bambu bundle.
`crates/slicer/tests/gcode.rs` parses both output styles and print sequences
to check coordinates, feeds, net filament, line links and cache reuse.
`crates/slicer/tests/job.rs` checks the job timeline, event links, heater
and fan transitions, cooling math, firmware capabilities and cache reuse.
With a GPU, `crates/viewport/tests/render_cube.rs` checks rendered pixels
for the whole preview, isolated stages, move playback and metric colors.
It writes images including `target/test-output/paths.png` and `target/test-output/motion.png`.
GPU tests skip when no adapter is available.

## Build notes

* `rust-toolchain.toml` pins Rust 1.100: `gpui-macros` 0.3.0 uses
  `str::trim_prefix`, which 1.99 does not have.
* `gpui_platform` needs the `font-kit` feature or no text is drawn, and
  `runtime_shaders` so it builds without Xcode's offline `metal` compiler
  (the active developer dir here is the Command Line Tools). With
  `sudo xcode-select -s /Applications/Xcode.app` you could drop `runtime_shaders`.
* Dev profile: `opt-level = 1` for our crates, `2` for dependencies, and
  reduced debug info to keep `target/` around 1 GB.
* Only macOS has the hardware viewport for now: `NativeView` is macOS-only in
  gpui 0.3. Other platforms build but show an empty viewport.

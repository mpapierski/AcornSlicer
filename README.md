# Experimental slicer

A 3D-printing slicer UI experiment: Rust, [GPUI](https://gpui.rs) 0.3 for the
interface, wgpu (Metal) for a hardware-rendered plate viewport.

![screenshot](docs/screenshot.jpg)

(The screenshot shows an earlier layout.)

## Crates

| crate | what | deps |
|---|---|---|
| `crates/mesh` | binary + ASCII STL parser, `Aabb`, `Plate` scene (drop to z=0, grid arrange, ray pick), planar slicer (`slice_plate`) | none (wasm-friendly) |
| `crates/pipeline` | Typed computation graph, content fingerprints, shared work and execution traces | blake3, rayon |
| `crates/slicer` | FDM stages, per-object options, integer polygon operations, print planning and G-code preview | mesh, pipeline, clipper2-rust |
| `crates/profiles` | Local printer, tool, process, material and firmware presets, inheritance, provenance and compatibility | mesh, slicer, serde_json |
| `crates/viewport` | Z-up camera, lit meshes, bed, path preview and stage inspection with 4× MSAA | wgpu, glam, slicer |
| `crates/app` | GPUI binary `slicer` with Prepare and Preview tabs, settings, Slices inspector and layer slider | gpui, gpui_platform, mesh, profiles, slicer, viewport |

## Try the slicing pipeline

1. Load a solid STL and choose **Slice plate**. **Process → Global → Strength**
   starts at **2 wall loops**, **3 top layers**, **3 bottom layers** and
   **15% sparse infill**. Click a field to type, or
   scroll over it to step. **Quality** controls first and regular layer heights
   (0.04–0.60 mm, both initially 0.20 mm) and extrusion widths. Setting the
   first width to zero uses the individual role widths on every layer.
2. In **Process → Objects**, click **Copy**. Change only the copy’s infill to
   30%. On a typical solid with room for infill, **Slices → Pipeline** shows
   new infill and path ordering for the copy, followed by plate assembly
   and motion planning. Switch branches with the buttons beside the object name.
   **Reset** restores the global field and can reuse the original plan.
3. Click a node to isolate its geometry on one layer. The inspector shows its
   settings, geometry count, input and output fingerprints, computation key
   and what changed since the previous preview at that layer index. Compare
   **Sparse area** output with **Infill** input. Select a skin mask to see
   which neighbouring layers it reads. Step through a block to see the top
   and bottom areas give way to sparse infill in the middle. Click
   **Show plate** to see walls (orange), top skin (green), bottom skin
   (purple) and sparse infill (blue) through the
   selected layer. Use the slider, ↑/↓, Shift for ten layers, or Home/End.
   Press `1` for Prepare and `2` for Preview.
4. On a stepped object, change only **Top layers**. Watch the top mask
   extend down from each ledge. The bottom mask and walls stay cached.
   Set both skin counts to zero to reproduce the earlier wall and infill paths.
5. In **Process → Global → Planning**, switch from **By layer** to **By object**.
   On a two-object plate with multiple layers, **Schedule**, **Travel** and
   affected downstream stages run. Select **Schedule** to see the previous,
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
   **Speed**, **Kinematics**, **Timing**, **Estimate**, **Commands** and **G-code**
   to run while geometry stays cached.
   Compare **Req. speed** with **Avg. speed**. Both use a scale from zero
   to the highest requested speed on the plate. **Avg. flow** shows the
   volume per move divided by its duration, scaled to the peak instantaneous
   flow. **Extrusion** shows millimetres of filament fed per move. The scales
   stay fixed while stepping through layers or moves.
8. Change only the filament diameter from 1.75 mm to 2.85 mm. On a warm
   plate, **Filament**, **Estimate** and **G-code** run for the new diameter.
   **Extrusion**, **Commands** and **Timing** stay cached. Check that the
   filament length drops while deposited volume and print time stay the same.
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
    Only the **G-code** node should run on the first change. Click **Commands**
    or **G-code** in the graph for counts, cache keys and a link to the listing.
    This preview assumes the nozzle is already at the first extrusion point.
    **Do not send it to a printer.**

The Slices graph follows the typed port dependencies. It expands one object
at a time and groups the other branches at the input to **Plate**. Dashed
lines carry scan direction. **Ran** (amber) counts computations, **Joined**
(blue) counts requests sharing work in progress, and **Cached** (green)
counts ready results. Each card covers the entire request, with amber taking
priority when some layers ran. Click a node to see the selected layer’s
action. **Output** cards inherit their producer’s color. They add no stage
executions. Inspecting the graph and scrubbing both previews reuse the report.

## Printer and process profiles

**Printer** has selectors for model, nozzle configuration, active tool on
multi-tool models, filament and process. Click a selector and type to filter.
Enter selects the first match and Escape closes the list. The built-in
Standard and Compact machines each have 0.4 mm and 0.6 mm configurations,
with PLA and PETG available offline. The initial job uses Standard, 0.4 mm,
PLA and a 0.20 mm process.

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
shows the bundle version, inactive procedure names, unsupported keys and
diagnostics. The registry lives in memory. The app never writes to the
vendor installation or fetches updates. Binary Orca archives and Prusa INI
bundles are outside this importer.

A printer change keeps compatible choices, tries the same preset family, then
uses the printer defaults or another listed compatible preset. Configurations
without a compatible process or material leave the active job intact. An
explicit job edit survives switches. **Reset** returns one field to the
current preset. **Reset profile edits** clears global edits and leaves
per-object overrides and job sequencing intact. Inspect a graph node to see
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
can change the multiplier, flow limit or retraction. Temperature and fan
settings alone have no execution stage yet. Returning to the original
selection can reuse the entire cached evaluation while it remains resident.

### Rust API

`profiles::Registry` stores typed presets. A `profiles::Job` selects a
printer configuration, a process, one material per physical tool, the active
tool and explicit edits. The slicer consumes only the resolved settings,
without profile IDs, versions, template text or provenance in computation keys.

```rust
let registry = profiles::Registry::local();
let job = registry.initial_job();
let resolved = registry.resolve(&job)?;
resolved.update_plate(&mut plate);
let options = resolved.options;
let plan = engine.plan_in_area(
    &plate, options.slice, options.strength, &object_overrides,
    options.planning, resolved.area,
);
```

The adapter uses standard-flow entries, one active tool, classic walls and
rectilinear fill. All walls use the outer wall speed and both skins use the
internal solid speed. Unsupported seam modes fall back to rear. Relative
role widths use the base process width. Vendor compatibility expressions
are listed as unevaluated. Tool offsets and the original bed origin are
metadata for future firmware lowering. The preview uses plate coordinates.
**Vendor procedures are inert. G-code is still the inspection-only motion
body, without machine startup, shutdown, heating, cooling or tool changes.**

## How slicing works

`slicer::Slicer::plan` builds an immutable graph of typed Rust ports for the
visible objects. `Slicer::plan_with` also accepts explicit `Planning` options.
`Slicer::slice` evaluates the independent leaves `plan.estimate`, `plan.validation`
and `plan.gcode` together. The report retains the estimate in `run.value`,
resolved motion and diagnostics in `machine`, assembled geometry in `plate`,
the typed `commands` and formatted `gcode` artifacts, and an execution trace.
Headless callers can evaluate any leaf independently or stop at `plan.print`
for geometric motion or `plan.commands` for the firmware-independent body.

```text
per object    mesh + Z + layer heights → batched contours

per layer     contours → regions
                           ├─ count + widths → walls → wall paths
                           │                 └─ fill area ─┐
                           ├─ look above → top mask ───────┤
                           └─ look below → bottom mask ────┤
                                                           ↓
                                                      split fill
                                             ┌─────────┬─────────┐
                                          top area  bottom area  sparse area
                                             ↓         ↓          ↓ + density
                                          top skin  bottom skin  infill

per layer     wall loops + three fill roles + seam → local path order
plate         local paths + order + instance IDs + XY offsets → plate paths
              nonempty visits + print sequence → schedule
              plate paths + schedule + travel policy → PrintPlan

machine       PrintPlan + extrusion multiplier → extrusion
              total and peak deposited volume + filament diameter → filament
              extrusion cross-sections + roles + speed settings → speed
              PrintPlan + retraction settings → retract and prime commands
              PrintPlan + XYZ axis limits → motion limits
              motion limits + speed + retract stops + corner setting → kinematics
              extrusion + kinematics + retraction → timing
              timing + filament consumption → estimate
              PrintPlan + bounds + build volume + reach + exclusions + clearance → validation

output        PrintPlan + extrusion + feed ceilings + retraction → Commands
              Commands + linear E mapping + formatting style → G-code
```

The slicer rounds local XY to integer micrometres, unions closed contours
using positive winding and offsets each region inward. Each wall centre
uses the sum of the preceding widths plus half its own width. With the default 0.45 mm
line width, the first two wall centre lines lie 0.225 mm and 0.675 mm from
the boundary. The remaining area starts at 0.90 mm. Offsets expand holes,
and walls stop where the feature disappears. Open contours are flagged
and visible in the Contours node, but excluded from regions. Rectilinear
infill alternates X and Y each layer. At 15% with a 0.45 mm sparse width,
the nominal pitch is 3 mm.
Zero walls makes the whole region available for fill. Zero sparse density
keeps walls and skins.

### Top and bottom skins

For a top depth of three, the top mask on layer 5 contains material on
layer 5 missing from **any** of layers 6–8. The bottom mask looks down
instead. The slicer treats missing layers beyond the object as air. This
also catches internal cavities, ledges and overhangs. Each mask reads only
normalized regions from its own object, independently of wall settings.

**Split fill** clips the masks to the area inside the walls, assigning top
skin first, then bottom skin, then sparse infill. Overlapping skins in thin
parts get one set of lines. Solid lines alternate X and Y with the layer
and use a pitch no greater than the active solid width (0.45 mm by default).
Each area has its own fingerprint.
Only a change in its geometry or path settings requires new lines. A
density edit leaves both masks and both solid path generators reusable.

### Print planning

**Order paths** stores references into the four local path sets. It visits
inner walls first, starting each closed loop at its rear or front vertex
with the lowest X breaking ties. Bottom skin, top skin and sparse lines
follow. Adjacent scanlines alternate direction, including the order of
fragments around holes. This stage can run independently for each layer.

**Plate** combines these references with the geometry, layer heights and XY
placements. **Schedule** reads just the nonempty object and layer addresses.
By layer visits objects in plate order at each height. By object exhausts
each object’s layers before starting the next. If the sequence changes but
the visits stay identical, travel can still be reused.

**Travel** transforms the paths into integer micrometres on the plate and
connects consecutive extrusions. Direct travel crosses at the higher of the
two endpoint heights. Lift adds 0.4 mm for the horizontal leg. There is no
assumed starting position or final parking move. `PrintPlan::segments()`
yields each start and its directed move, including destination, role,
object, layer, extrusion width and height.

### Machine planning

`Planning::machine` contains three independent setting groups. Each stage
uses only its own settings and typed inputs. The preview defaults are
illustrative and have no association with a specific printer.

- **Extrusion** uses a nominal rectangular bead. Volume in mm³ equals
  length × width × layer height × extrusion multiplier (default 1.0).
  Travel deposits zero material. A separate output holds total volume
  and the largest single deposit. Compensated summation reduces sensitivity
  to the order in which the same deposits are visited.
- **Filament** divides these two volumes by the filament cross-sectional
  area (π × radius², default diameter 1.75 mm). It returns consumption
  totals for **Estimate** and a separate `FilamentMapping` for **G-code**.
  A diameter edit needs no pass over the moves to estimate consumption.
  Retracting and restoring the same filament consumes no additional material.
- **Speed** requests 45 mm/s for walls, 80 for sparse infill, 35 for skins
  and 150 for travel. The flow limit (12 mm³/s by default) caps extrusion
  speed at maximum flow divided by the effective bead area. Speed reads a
  projection of extrusion containing the feature and area of each move.
  Changing filament diameter alone leaves this projection unchanged.
- **Retraction** brackets a continuous travel between extrusions with a
  single pair of filament moves. The default is 0.8 mm each way at 30 mm/s
  for at least 2 mm of XY travel. Z motion contributes to time only. Zero
  retraction distance disables the stage’s commands.
- **Motion limits** projects the machine’s XYZ velocity and acceleration
  limits onto the unit direction of each segment. For example, on a diagonal
  that travels 3 mm in X and 4 mm in Y, an X limit of 60 mm/s permits a
  path speed of 100 mm/s, subject to the Y limit and material flow.
- **Kinematics** combines those limits with flow-limited feed rates. A
  junction-deviation model estimates corner speeds. A backward pass limits
  speeds for upcoming stops, then a forward pass limits acceleration.
  Straight segments can carry speed through their shared endpoint. Reversals,
  the start, the end and filament-only commands require a stop. A short
  move has a triangular speed profile when its ramps meet before it reaches
  the feed ceiling. Longer moves can cruise at that ceiling.
- **Timing** sums modeled XYZ times and the constant-speed duration of both
  sides of each retraction. It excludes heating, homing, extruder acceleration
  and firmware-specific overhead. Changing retraction speed preserves the
  stop indices used by kinematics.
- **Estimate** combines the cached timing and filament totals in constant
  time. Headless callers can request `plan.timing` or `plan.filament`
  independently. A missing or zero filament diameter prevents linear E
  conversion but leaves timing and volumetric commands available.
- **Validation** checks visible mesh bounds, deposited bead extents and
  travel segments, including lifts. On a sequential plate, it also sweeps
  a square toolhead footprint against the bounding boxes of finished parts,
  including the descent to the next part. It uses a conservative gantry
  spanning the full bed. Warnings are grouped by object, cause and obstacle.
  This model can flag empty space in concave parts and does not model
  the actual toolhead mesh, fixtures, or collisions during layer-by-layer
  printing. Warnings leave the preview available for inspection.

`Planning::profile` contains the resolved Cartesian motion limits, Z height
and clearance. The plate owns the XY dimensions and `plan_in_area` takes
the remaining `PrintArea` constraints. Only Validation keys the plate limits,
exclusion polygons and tool reach.

`report.machine.print` retains the geometric `PrintPlan`. Its move indices
also address extrusion, requested rates, directional limits and kinematics.
`report.machine.validation.warnings` contains object IDs and the first
affected move for each path diagnostic. `report.machine.steps()` interleaves
motion and signed filament-only commands in execution order. On a motion
step, `deposit.volume_mm3` is the deposited volume and `filament_mm` is the
resolved feed length. `rate.actual_mm_s` is the flow-limited request and `motion.feed_mm_s`
is the machine-limited feed ceiling used by the emitter. The modeled
entry, peak and exit speeds describe the estimated motion under that ceiling.
Supports, bridges, thin-wall and gap recovery remain outside the preview.

### G-code inspection

**Commands** preserves the execution order of either print sequence. The
single-tool `CommandStream` records the required start position and typed
travel, extrusion, retract and prime commands. `Command::Extrude` carries
`volume_mm3`. Retract and prime distances remain linear filament lengths.
Kinematics exposes the feed
ceilings as a separate output. Changing only acceleration or junction deviation
can change the estimate while preserving both output stages. Validation runs
independently so warnings remain inspectable.

**G-code** emits a deterministic Marlin-style motion body. The header records
the assumed start in a comment, then selects millimetres (`G21`), absolute
XYZ (`G90`) and relative filament (`M83`). The emitter converts each deposit
to linear E using the active mapping. Each command becomes one `G1` line.
XYZ retains integer micrometre precision. Feed is converted to mm/min and
rounded down to 0.001 mm/min. Deposition carries rounding error between
segments at six decimal places. Retraction and prime use exactly opposite E
distances. `Planning::gcode` selects `GcodeStyle::Plain` or `Annotated`.
Empty jobs produce an empty listing.

`report.gcode.as_str()` returns the text. `line`, `move_for_line` and
`line_for_move` use zero-based indices in Rust. The virtualized inspector
displays one-based numbers and only lays out visible rows. Header lines
have no move. A move points to its XYZ line, even when a filament command
precedes it. Without GPU playback the listing remains readable.

The motion body omits homing, heating, initial positioning, startup priming,
parking and shutdown. It is for inspection only. There is no print or export
action.

### Reuse and preview budgets

Each stage’s cache key hashes its Rust type, algorithm version, effective
settings and input content. Infill consumes the remaining area’s fingerprint,
so changing wall count only invalidates infill if that area changes. XY
translation affects assembly and travel. Separate instances with identical inputs
can share work. The Rayon pool evaluates independent objects and layers in
parallel. After a burst of edits the app waits 120 ms before starting a new
request. An in-progress stage finishes for reuse, and only the latest
revision can replace the preview.

The process-local cache keeps multiple versions under an estimated 256 MiB
budget, evicting least recently used results. The active report retains its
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
Use `.range(40..46)` for a
half-open range or `.all()` for an ordered `LayerStack<T>`. The app requests
the whole plate for interactive scrubbing.

- `map` runs a typed stage. `map_first` selects a separate stage configuration
  for layer zero. Only the chosen configuration enters the key for each layer.
  `select` exposes one output. `zip` pairs inputs with matching physical schedules.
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

The FDM graph uses `mesh::slice_mesh` on each object. The lower-level
`mesh::slice_plate(&plate, &SliceSettings { layer_height: 0.2, first_layer_height: 0.2 })`
cuts every visible object at the middle of each layer and returns, per
layer, closed contours in world XY: outer loops counter-clockwise, holes
clockwise. Triangles are welded by exact vertex position and segments are
chained by shared edge, so loops close exactly without distance tolerances.
Messy meshes are repaired before cutting. Triangles stored more than once
(either way round) are taken as connected regions: a region two touching
bodies share is dropped, which joins them, so long as that leaves every
edge around it used an even number of times; any other region (one side of
a body stored double-sided, a whole body stored twice, a double-sided body
with an opening) keeps one copy. Triangles are then wound to agree with
their neighbours, so each connected shell faces one way (the way most of
its area faced), and each shell's volume is measured with its openings
capped. Shells whose openings run along each other (a surface tessellated
in pieces, such as a bore or pocket stored apart from the face it opens
into) count as one part, wound to agree where they meet. Rays cast from
each part, against all parts with their openings capped (so a crack in an
outer skin does not let them out), tell which parts it lies inside; a part
counts as inside another only if every ray says so. An outermost part is
turned to face out; a part facing the other way from the part around it is
a void (or an island in one) and is turned along with it, since a body
exported inside out has its voids inside out too; a part facing the same
way is a body of its own and faces out. Parts the rays cannot judge are
voids when they face inward and sit inside another part's bounding box.
Shells too flat to have a volume follow the mesh as a whole. Overlapping
bodies are not merged, so where one reaches into another's void or hole,
the void wins in that spot.
Triangles with NaN or infinite coordinates are skipped (the STL reader
rejects such files). In each layer, loops that touch at a shared edge are
split apart, and chains broken by non-manifold edges are joined and given
their direction by a length-weighted vote of their segments, or by how they
nest when the vote is close. Chains that end within a hair (a millionth of
the model's size) of where another starts are joined too: that is a
T-junction, a vertex lying on another triangle's edge, which CAD exports
often have. Contours that still cannot close are kept as open polylines and
counted. Points within a micron of the outline are
dropped (Douglas-Peucker). At most 200,000 layers are made;
`slice_plate_with` takes a cancel flag. The Benchy slices into 240 layers,
758 contours, 0 open loops in about 140 ms.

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

`crates/pipeline/tests/layers.rs` checks indexed requests, overlapping ranges,
window dependencies and schedule validation. `crates/slicer/tests/flow.rs`
checks repeated layers, a single changed cross-section, object edits,
copies, placement changes, holes, disconnected parts and open surfaces.
`crates/slicer/tests/skins.rs` checks skin depths, intersections, thin
parts, gaps, one-layer edits, per-object overrides and cache reuse.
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

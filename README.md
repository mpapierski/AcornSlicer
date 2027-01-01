# AcornSlicer

AcornSlicer is an experimental 3D-printing slicer written in Rust. Its slicing algorithms
are ports of Bambu Studio's. They run as a graph of stages that reuses work down to
individual objects and layers. The desktop app uses [GPUI](https://gpui.rs) 0.3 and a wgpu
(Metal) plate viewport.

**For a Bambu Lab X1 Carbon (X1C) it writes the same program for the printer as Bambu Studio
02.09.02.62, byte for byte**, for all 107 parts and for 1,033 of the 1,038 settings that [we
compare](docs/studio-parity.md). Our checks refuse the other five. Settings [without a
port](docs/studio-ledger.md#not-ported), such as supports, are left out, and the app names
them.

An X1C has printed two files of earlier revisions, a test block and 3DBenchy. The algorithms
of those revisions are gone, and [the records](docs/benchy-x1c.md) have no print with
today's paths. [Export](#local-x1-carbon-g-code-export) supports one checked PLA Basic
configuration.

[![Sliced 3DBenchy beside the graph of stages in the Slices panel](docs/screenshot.jpg)](docs/screenshot.jpg?raw=1)

*3DBenchy at layer 240 of 240, after an edit of the infill from 15% to 30%. Green marks
cached stages and orange marks stages that ran again. The picture is older than the present
algorithms: its graph has stages that are gone, and today's has others. [View it at full
resolution](docs/screenshot.jpg?raw=1).*

**Contents:** [Goals](#project-goals) · [What holds today](#what-holds-today) · [Run](#run)
· [A tour](#a-tour-of-the-app) · [Profiles](#printer-and-process-profiles) ·
[Library](#use-it-as-a-library) · [How slicing works](#how-slicing-works) · [Machine
planning](#machine-planning) · [G-code and checks](#print-jobs-and-g-code) · [X1
Carbon](#x1-carbon) · [Templates](#standalone-g-code-templates) · [Tests and
tools](#tests-and-tools) · [Crates](#crates) · [License](#license)

## Project goals

- **The same program as Bambu Studio.** Port its algorithms faithfully, and compare the
  listings byte for byte, [on GitHub](docs/studio-parity.md#in-ci) for each pull request and
  each push to `master`. There is one engine. It has no algorithms of our own, and no option
  that Studio does not have changes a path. The ledger has the [few
  things](docs/studio-ledger.md#ours-alone) that are ours.
- **Same inputs, same toolpaths.** For a fixed plate, settings and seeds, a fresh slice, a
  cached slice and an edit followed by undo agree, whatever the number of threads. See [what
  holds today](#what-holds-today).
- **Make every edit explainable.** Recompute only the objects, layers and stages that an
  edit reaches. Show the dependencies, settings and intermediate geometry in **Slices**, so
  you can see what changed and what was reused.
- **Check the generated paths.** Before an export, [replay the
  listing](#g-code-replay-and-checks) and check its flow, travel, retractions and labels,
  and whether the paths have something below them.

## What holds today

Move one of two parts across the plate. The order of the print may change, but each part
still has the same walls and infill. AcornSlicer reuses those paths and only plans the plate
again. The result is what slicing the edited plate from scratch gives.

These tests check specific edits with a warm cache. The H2C cases need the installed Bambu
Studio profiles for both printers.

| Edit | What the test verifies | Test |
|---|---|---|
| Move one object in XY | None of the stages that make the paths of a part run again. | [`architecture.rs`](crates/slicer/tests/studio/architecture.rs) |
| Add a box on the side of a part, or one more layer | The mesh is cut again. Only layers near the edit, as far as shells reach, compute again, apart from the seam candidates, which look at the whole mesh. All results and the G-code equal a cold slice. | [`architecture.rs`](crates/slicer/tests/studio/architecture.rs) |
| Change the first layer height of a block | The sections of all ten layers stay the same. Nearly all stages run again only for the first layer: bridge candidates run for two, vertical shells for three, and seam candidates for all. | [`flow.rs`](crates/slicer/tests/flow.rs) |
| Change the wall resolution | The walls and what follows them run again, the contours do not. Undo runs nothing. | [`edits.rs`](crates/slicer/tests/studio/edits.rs) |
| Repeat a section | A tower of 100 equal layers, without top and bottom, computes one set of outer walls, two sets of all walls, as the first layer has none below, and two directions of infill. | [`flow.rs`](crates/slicer/tests/flow.rs) |
| Duplicate a part, or make it higher | A copy runs no stage of its own. Equal layers of a higher and a lower block are the same work. | [`edits.rs`](crates/slicer/tests/studio/edits.rs) |
| Change only the dialect to Klipper | Only the G-code listing runs again. | [`jobs.rs`](crates/profiles/tests/jobs.rs) |
| Switch the active H2C tool | Only the brims and validation run again. The brims stay the same unless the area of the tool cuts them, so no path is planned again. | [`jobs.rs`](crates/profiles/tests/jobs.rs) |
| Switch from X1 Carbon to H2C, then to PETG | Both edits preserve the placed deposits. Of the object only the walls are made again, because those of the H2C have no arcs. Restoring the original job recomputes nothing. | [`jobs.rs`](crates/profiles/tests/jobs.rs) |

[`architecture.rs`](crates/slicer/tests/studio/architecture.rs) also compares the key and
the output of every stage, and the G-code, on small parts with the settings of an X1 Carbon:

| Case | What the test verifies |
|---|---|
| Slice with 1, 3 and 8 threads | Every stage and the G-code are the same. |
| Edit speeds, infill, acceleration, flow limit, layer time, retraction, wipe or seam gap | The result equals a cold slice. Undo recomputes nothing. No stage gives the same output again because of a setting that it does not read. |
| Edit each number among the settings, and each setting that is no number, from many configurations, such as no walls, thick bridges, other seams, and two objects printed one after the other | The result equals a cold slice. Stages only run if they declare the setting, or if something before them changed. |
| Edits of a listing with the printer's start, layer and end procedures | The result equals a cold slice. Undo recomputes nothing. |
| Print a single object by object in place of by layer | The same print. Nothing runs again. |
| Change all settings one after the other, each also while its neighbours in the list have other values | Each slice uses what all edits before it left in the cache, and equals a cold one. |

The [`--architecture`](docs/studio-parity.md#check-the-graph) mode of the parity tool makes
these checks on larger parts. It also compares the result with that of a fresh process, and
undoes an edit with the cache of the app. GitHub runs it for five public parts, and the undo
for all 53.

### Not claimed yet

| Claim | Status |
|---|---|
| Same output with any thread count, for all settings | Checked only with the settings of the X1 Carbon. |
| Same output in a fresh process | The parity tool checks it, on GitHub for five public parts. `cargo test` does not: its cold slices use a new slicer in the same process. |
| Undo that never recomputes | Only while the results fit the [cache](#reuse-and-preview-budgets). Three of the 107 parts need more than its 384 MiB. |
| Same output on every platform | Not promised. The sine comes from the C library of the system, as in Bambu Studio. Larger parts can differ in a last digit: 5 of the 107 listings recorded on a Mac do on Linux. |
| Cache that survives restarts | The cache is process-local. Fingerprints use Rust's `Hash` encoding, which has no stable on-disk format. |
| A listing like Studio's for other printers | The paths are made by the same ports. The G-code is our own generic listing, which has none of the printer's procedures. |
| Supports, rafts, Arachne walls, several materials | [Not ported](docs/studio-ledger.md#not-ported). |

A goal for later are supports in a branch of their own, so that an edit of the infill or of
the seam can reuse them. Random choices would come from a seed of the project. With the same
inputs and seed you should get the same tree, which is where the name comes from.

## Run

The app is built and tested on macOS only. The libraries and the [command
line](#local-x1-carbon-g-code-export) also work on Linux.

```sh
cargo run --release -p app --bin slicer -- path/to/model.stl   # files are optional
```

For a proper macOS app identity (Dock icon, focus, permissions), wrap the binary in a bundle
and open that:

```sh
cargo build -p app && scripts/bundle-macos.sh && open "target/debug/Experimental Slicer.app"
```

Controls: left-drag orbits, right- or middle-drag pans, the wheel or a pinch zooms. Click an
object to select it, and empty space to clear the selection. Add files with **Add STL** or
by dropping `.stl` files on the window. Drag the sidebar's edge to resize it. « or Shift+Tab
hides it.

The app slices and shows a print. It has no connection to a printer. Only
[Export](#local-x1-carbon-g-code-export) writes a file that is meant for one.

## A tour of the app

1. Load a solid STL and choose **Slice plate**. **Process → Global → Strength** starts at
   **2 wall loops**, **3 top layers**, **3 bottom layers** and **15% sparse infill**. Click
   a field to type, or scroll over it to step.
2. In **Process → Objects**, click **Copy**. Change only the copy’s infill to 30%. **Slices
   → Pipeline** shows new **Fills** for the copy, followed by the order, the travel, the
   speeds and the G-code of the plate. Switch branches with the buttons beside the object
   name. **Reset** restores the global value and can reuse the original plan.
3. Click a node to isolate its geometry on one layer. The inspector shows its settings,
   counts, fingerprints and what changed since the previous preview. Compare **Surface
   types**, **External surfaces** and **Fill groups** to see how a layer is divided, and
   **Fills** for the lines in it. Click **Show plate** to see all paths through the selected
   layer. Use the slider, ↑/↓, Shift for ten layers, or Home/End. Press `1` for Prepare and
   `2` for Preview.
4. On a stepped object, change only **Top layers**. **Vertical shells** run again, and the
   solid areas reach farther down from each ledge. The walls stay cached.
5. In **Process → Global → Planning**, switch from **By layer** to **By object**. With two
   objects **Print order** and **Travel** run, and the paths of each object stay cached.
   Watch for clearance warnings in **Slices**. They come from Bambu Studio's rule for the
   places and heights of the objects, so they link to **Show object**. If the nozzle itself
   goes through a finished object, there is a note, and **Show move** has the path. Neither
   certifies a safe print. Each message says what it means. Warnings come first, and with
   one of them there is no file for a printer. Notes block nothing.
6. Select **Moves** at the bottom of Preview. Drag the horizontal slider or press ←/→ to
   step through the plan. The current move is yellow. Toggle **Travel** to show or hide the
   ways between paths.
7. In **Process → Global → Speed**, lower **Max volumetric flow** to 3 mm³/s. **Path
   speeds**, **Layer G-code** and what follows run, while the walls and fills of each object
   stay cached. Compare **Req. speed**, **Avg. speed**, **Avg. flow** and **Extrusion**
   among the colours. **Req. speed** is what Studio takes for a path before the filament
   limits it, so it stays, and **Avg. speed** falls.
8. Open **Slices → G-code**. Select a motion line to highlight its segment in yellow, or
   step through the machine commands with **‹ Event** and **Event ›**.
9. On a cube of 10 mm, set **Fan threshold** to 60 s and **Minimum fan** to 20% in
   **Process → Global → Job**. **Part fan** runs: now the fan follows from the time of a
   layer. Then set **Minimum layer time** to 30 s. **Layer G-code** slows the layers down,
   and **Layer times** shows how long they take, about 24 s. They would need to be slower
   than the **Minimum print speed** to get to 30.

A card that is amber ran for some of its layers, a green one came from the cache, and a blue
one shared work that was in progress. A stage that the object does not need says **Not
needed**. The cards below **Paths in the view** have the colour of the stage that made what
they show, and add no work. Looking at the graph and scrubbing the previews reuse the
report.

## Printer and process profiles

**Printer** has selectors for model, nozzle configuration, active tool on multi-tool models,
filament and process. Click a selector and type to filter. Enter selects the first match and
Escape closes the list.

The built-in **Standard** (220 mm) and **Compact** (180 mm) printers each have a 0.4 mm and
a 0.6 mm nozzle, with PLA and PETG, and work without any files. The materials are ours. The
processes have layers, widths, shells, infill and speeds of ours, and no accelerations. They
have Classic walls and no skirt, because Arachne and skirts have no port. Everything else is
what Studio takes for a setting that a preset leaves open: a single wall on top surfaces,
aligned seams, automatic brims, and curves as lines.

The app reads unpacked JSON bundles on a background worker at startup. On macOS it looks in
`Contents/Resources/profiles` under BambuStudio.app and OrcaSlicer.app in /Applications. Set
`SLICER_PROFILE_PATH` to replace the search paths with a manifest or directories of
manifests, separated by the platform path separator. A `Vendor.json` manifest references
files below its sibling `Vendor/` directory.

```sh
SLICER_PROFILE_PATH=/path/to/profiles/BBL.json cargo run --release -p app --bin slicer
```

- **Inheritance.** A local field wins over an included one, which wins over the inherited
  base. Old names of settings are brought up to date in each file before that, as in Studio.
  Cycles, missing references and malformed values are reported per preset.
- **Unknown names.** A name that we do not know, in a setting with a list of values, becomes
  Studio's default, as in Studio, and the preset says so. There are two exceptions: an
  unknown G-code flavour is refused, and an unknown sparse pattern becomes rectilinear,
  because Studio's default, cubic, has no port. The presets of Studio have only names that we
  know.
- **Diagnostics.** The app names each value of the presets that Studio would print with and
  we do not: a number finer than ours, and a setting [without a
  port](docs/studio-ledger.md#not-ported). The first three are below the selectors.
  **Profile details** has all of them, the version of the bundle and the names of the
  scripts. The comparison with Studio [fails](docs/studio-parity.md#check-it) for a setting
  that the importer neither reads nor names, unless there is a reason why Studio prints the
  same.
- **Other vendors.** All processes use the same ports. A setting that a process leaves open
  has Studio's default, except line widths, which follow `line_width`, or are 0.45 mm
  without it. OrcaSlicer's names are read as well. `extruder_clearance_radius` is not, as in
  Studio.
- **Switching.** A printer change keeps compatible choices, tries the same preset family,
  then uses the printer's defaults. An explicit edit of the job survives. **Reset** returns
  one setting to the preset, also one that is no number, and **Reset profile edits** all
  global ones.
- **Places.** Changing printers or bed dimensions preserves the place of each object. The
  sidebar offers **Arrange on bed** when one may no longer fit. Green outlines show
  printable boundaries that are no rectangle, red marks exclusions and amber the reach of
  the active tool.
- **Build plate.** **Printer → Build plate** lists the surfaces that the filament has
  temperatures for. Choose the one fitted to your printer.

Binary Orca archives and Prusa INI bundles are outside this importer. The registry lives in
memory. The app never writes to the vendor's installation or fetches updates. Inspect a
graph node to see whether a value comes from the preset, an edit of the job or an object. It
names the preset that defines the value, also an inherited one.

## Use it as a library

`profiles::Registry` has the presets. A `profiles::Job` selects a printer configuration, a
process, one material per tool, the active tool and explicit edits. `resolve` turns it into
the options of a plan. This slices a block with the first built-in printer and prints the
listing:

```rust
use mesh::{Mesh, Plate};
use profiles::Registry;
use slicer::Slicer;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let registry = Registry::local();
    let job = registry.initial_job();
    let resolved = registry.resolve(&job)?;

    let mut plate = Plate::default();
    resolved.update_plate(&mut plate);
    plate.add("block", Mesh::cuboid([0.; 3], [20., 20., 5.])).ok_or("Empty mesh")?;

    let options = resolved.options;
    let slicer = Slicer::default();
    let of_objects = HashMap::new(); // settings that single objects have for themselves
    let plan = slicer
        .plan_in_area(
            &plate, options.slice, options.strength, &of_objects, options.planning, resolved.area,
        )
        .with_procedures(resolved.procedures)
        .with_replay();
    let report = slicer.slice(plan, &AtomicBool::new(false))?;

    println!("{}", report.gcode.as_str());
    println!("; {} issues", report.checks().ok_or("No replay")?.issues.len());
    Ok(())
}
```

`Registry::local()` has the built-in presets and those of the installed slicers,
`Registry::native()` only ours. `mesh::parse_stl` reads a file. `import_manifest` adds the
presets of one vendor, `job_for` makes a job for a printer, and `job.overrides.capture`
edits a number of it. Set `job.overrides.dialect` to `Some(Dialect::Marlin)` or
`Some(Dialect::Klipper)` for a generic listing.

`Slicer::slice` evaluates the estimate, the validation, the listing and, if they are
attached, the procedures, the replay and the export together. Callers can also ask for less,
such as `plan.print` for the moves or `plan.job` for the print without a dialect, or for
[one layer](#layer-evaluation). The report has the estimate in `run.value`, motion and
diagnostics in `machine`, the paths in `plate`, the listing in `gcode`, and what each stage
did in `run.events`.

## How slicing works

`Slicer::plan_in_area` builds a directed acyclic graph (DAG) of typed stages for the visible
objects. Nothing runs before a result is asked for. Independent objects and layers run in
parallel, and a cached result can serve more than one of them.

```mermaid
flowchart TD
    accTitle: From the mesh to a checked listing
    mesh["Layers and outlines"] --> walls["Walls"]
    walls --> surfaces["Surfaces"]
    surfaces --> fills["Infill"]
    walls --> seams["Seams"]
    fills --> plate["The plate: order, travel, speeds, layers as G-code"]
    seams --> plate
    brims["Brims"] --> plate
    plate --> job["Machine and job"]
    job --> code["Listing"]
    code --> replay(["Replay and checks"])
    plate --> validation(["Validation"])
```

The algorithms are Bambu Studio's. [`crates/studio`](crates/studio/src/lib.rs) has the
ports, on Studio's integer grid of 10 nm, and
[`crates/slicer/src/native`](crates/slicer/src/native.rs) runs them as stages, each with the
state that Studio has at that point. The [ledger](docs/studio-ledger.md) names Studio's
functions with our files, the evidence, and every difference that remains. So this page only
says what each stage gives.

The tables have the stages in their order, with the names that they have in the code.
**Slices → Pipeline** shows the graph of the selected object, with a heading for each part
of the work: Outlines; Walls, fills and seams; Order of the paths; Paths in the view; Moves;
Material, speed and cooling; Print job; Scripts of the printer; G-code; Checks of the
G-code; and File. Headings that have nothing to show are left out.

Each stage of a print has a card with its name. Four have a shorter title: **Travel
overhangs** for **Overhangs under travels**, **Islands** for **Check islands**, **Hook
order** for **Hook schedule**, and **Printer lines** for **Printer commands**. What **Moves
of the plan** gives is on four cards, **Retract gaps**, **Transfers**, **Retraction** and
**Acceleration**. The few stages without a card are listed with the reason in `WITHOUT_CARD`
in [`combinations.rs`](crates/app/src/inspector/graph/combinations.rs), and a test checks
the list.

A card counts what the stage gave for the layer, and draws it if there is something to draw.
It has the fingerprints of the input and the output, and the settings that the stage reads
with the place where each comes from. It says what the preview before had, and which edited
setting is behind a change.

### Layers and outlines

| Stage | What it gives |
|---|---|
| **Layer heights** | the top of each layer, and where the mesh is cut: in the middle between two tops |
| **Contours** | the closed loops of all layers. The mesh is cut once for an object |
| **Slice closing** | the material of each layer: loops united, gaps narrower than twice the **Slice gap closing radius** closed, and the outlines simplified |
| **Footprint** | the first layer, narrower by the elephant foot compensation where there is room. Without compensation there is no such stage |
| **Bottom repair** | layers near the bed that have no room for a line take the shape of the first one that has. Empty layers at the top and the bottom are left out |
| **Islands** | the separate pieces of each layer, in the order in which the nozzle visits them |
| **Island rings**, **Regions** | the same outlines for checks and views, in 10 nm and in micrometres |

### Walls

| Stage | What it gives |
|---|---|
| **External walls** | the outer wall of each island, and single lines where no loop fits if thin walls are detected |
| **Open tops** | what the layer above leaves open, where a single wall is enough |
| **Classic walls** | all loops and the gaps between them. Walls are split where less of their width is supported, for slower speeds. With 0 walls **Islands without walls** takes its place |
| **Inside walls** | the gap fill, and the area that is left for infill, with its overlap |
| **Arc fitting** | paths without needless points, and arcs if the process fits some. It runs once more for infill |
| **Overhang lines** | walls over air with the lines of bridges |

### Surfaces

| Stage | What it gives |
|---|---|
| **Surface types** | which parts of a layer are a top, a bottom over air, a bottom on the bed, or inside |
| **Fill surfaces** | the same inside the walls |
| **Shell surfaces** | what a layer asks of the solid layers above and below it |
| **Vertical shells** | solid infill where the layers near by do not hold or cover enough, at most as deep as the top and bottom layers. If they are disabled, **Prepared surfaces**, **Shells above bottoms** and **Shells below tops** take its place |
| **External surfaces** | tops, bottoms and bridges over air, grown so that they hold on to what is beside them, and the direction of the bridges |
| **Small sparse areas** | solid infill in place of sparse areas that are too small |
| **Bridge candidates** | solid areas with only sparse infill or nothing below |
| **Infill below bridges** | the sparse lines of the layer below, for the bridges to hold on to |
| **Bridge clusters** | which layers have bridges that build on each other |
| **Bridges over infill** | the areas and directions of these bridges, cluster by cluster |
| **Infill surfaces** | the surfaces with the bridges cut out |
| **Sub-top surfaces** | the solid layer below wide tops, which can have a pattern of its own |

### Infill and seams

| Stage | What it gives |
|---|---|
| **Fill groups** | areas that get the same lines, with pattern, density, direction and width |
| **Fills** | the lines of each area, and which parts of them have nothing below |
| **Surface visibility** | how well each part of the surface is seen from outside |
| **Seam candidates** | where a wall could start, with its angle, visibility and overhang |
| **Aligned seams** | the chosen starts, along smooth curves through the layers. **Random seams** do it layer by layer, and the nearest are chosen in the order of the print |
| **Overhangs under travels** | where a lift has to clear an overhang. Only if the lift is **Auto** and higher than 0, and there is a retraction |

### The plate

| Stage | What it gives |
|---|---|
| **Brims** | the brims of all objects, and where they end |
| **Print order** | each layer of the plate, by layer or by object: the objects, their islands, walls and fills, one after the other. Each layer starts where the nozzle ended the last one |
| **Deposited paths** | the paths as they go to the bed, rounded to whole micrometres |
| **Plate**, **Deposits** | all paths of the plate, and the same as one list with the gaps between them |
| **Travel moves** | the way to each path, with retraction, wipe and lift, and the accelerations |
| **Moves of the plan**, **Travel** | these moves in whole micrometres, and every move of the print in X, Y and Z |
| **Path speeds** | the speed of each path by kind, overhang, size of the loop, first layer and flow limit |
| **Layer G-code** | the text of each layer, after the slowdown for cooling |
| **Part fan** | the fan of each layer and over each overhang |

If objects are printed one after another, a layer in **Print order**, **Travel moves**,
**Path speeds**, **Layer G-code** and **Part fan** belongs to one object, and those of the
first object come before those of the next.

**Machine planning** and what follows have [sections of their own](#machine-planning).

### What an edit runs again

A stage only runs if it reads the setting, or if something before it gave another result. So
an edit starts somewhere in the tables above, and everything before that stays cached. What
follows runs layer by layer, only as far as the results differ.

| Edit | The first stage that runs |
|---|---|
| Layer height | **Layer heights**, **Contours** |
| Gap closing, elephant foot, width of the first layer | **Slice closing** or **Footprint**, then **Bottom repair** |
| Wall resolution, outer wall width | **External walls** |
| Number of walls, a single wall on top | **Classic walls** |
| Infill overlap, width of sparse or solid infill | **Inside walls** |
| Top and bottom layers, smallest sparse area | **Vertical shells** |
| Angle of bridges over air | **External surfaces** |
| Density, pattern and direction of the infill | **Infill below bridges**, **Fill groups**, **Fills** |
| Place of the seams | **Seam candidates** |
| Place of an object | **Brims**, **Print order** |
| Print sequence, with several objects | **Print order** |
| Speed of walls, flow limit | **Path speeds**. On layers where a loop is cut because its speed changes gradually, **Print order** runs before it |
| Retraction, lift | **Travel moves** |
| Distance of the wipe, with a retraction at layer changes | **Print order**, because a layer starts where the last wipe ended, then **Travel moves** |
| Shortest time of a layer, slowest speed | **Layer G-code** |
| Fan | **Part fan** |
| Diameter of the filament | **Filament**, **Layer G-code** |
| Temperatures | **Thermal**, and the procedures of the printer that read them |
| Limits of the axes | **Motion limits** |
| Room for the print head, with objects one after another | **Validation** |
| Firmware from Marlin to Klipper | **G-code** |

`edits.rs` [checks](crates/slicer/tests/studio/edits.rs) the first stage of an object for 41
numbers and 5 switches. In an X1 Carbon print the listing, its time and its replay follow
most edits. A single object has the same print in both sequences.

The slicer records the settings that a stage reads beside the ports that consume them:
numbers as `OptionKey`, others as `Switch`. `Report::setting_inputs(node, layer)` gives them
for a layer. Profile names and the origins of settings stay outside the cache keys.

### How reuse works

[`crates/pipeline`](crates/pipeline/src/lib.rs) has the graph. A stage's cache key is a
BLAKE3 hash of its Rust type, algorithm version, effective settings and input fingerprint.
Each output gets a content fingerprint of its own. If a stage runs again and returns
identical content, the input of the next stage is unchanged, and it can reuse its result.

Concurrent requests for the same key share work in progress. A thread that others wait for
does not wait for the pool itself, so they cannot block each other. The same seed and the
same order of ties make randomized steps repeatable: samples of the visibility of seams and
the order of monotonic lines have fixed seeds and Studio's generators, and random seams
follow from the place of the wall.

Most stages run for a layer. [Those for a whole object or
plate](docs/studio-ledger.md#stages-for-a-whole-object-or-plate) do so because Studio's
algorithm reads all layers at once. From **Print order** on, a layer also reads what the one
before it left: the nozzle, the last path, the filament. It runs again only as far as that
differs.

### Layer evaluation

A `LayerPort<T>` is a single node in the graph with a result for each layer. Each requested
`(node, LayerId)` has one result in the evaluation, even when several stages need it.
`LayerId` is zero-based in Rust and displayed as a one-based number in the inspector.

```rust
let branch = &plan.branches[0];
let one = branch.interior.at(slicer::LayerId(7));
let run = slicer.engine.evaluate(&one, &AtomicBool::new(false))?;
let area = run.output(&one);
```

This cuts the object, closes its slices, and then computes the walls and the area inside
them only for the eighth layer and those that it reads. It skips the infill, other objects
and the plate. Use `.range(40..46)` for a half-open range or `.all()` for an ordered
`LayerStack<T>`.

- `map` runs a stage for each layer. `map_first_only` runs one on the first layer, and the
  others pass on unchanged. `select` exposes one output and `derive` a smaller key. `zip`
  pairs inputs with the same schedule. `only` leaves out layers at the ends, `padded` puts
  empty ones in their place again.
- `window(-2..=3)` reads two layers below through three above, with `None` for neighbours
  that are not there.
- `scan` and `scan_down` carry a typed state between adjacent layers. Only the input and the
  incoming state enter each key. A change can rejoin the cached rest when both agree again.
- `context` makes inputs derived from the schedule explicit, such as the height of a layer.
  So equal layers of a block share their work.

### Reuse and preview budgets

The process-local cache keeps several versions within an estimated 384 MiB and evicts the
least recently used results. Set another budget with `Slicer::with_cache_budget(bytes)`. The
active report keeps its own references. After a burst of edits the app waits 120 ms before a
new request. A stage in progress finishes for reuse, and only the latest revision can
replace the preview.

Preview uploads run on a worker in chunks of at most 8 MiB. If the preview and the inspected
geometry would exceed 1 GiB on the GPU, the summary says how many top layers were omitted.
The GPU stores coordinates apart from a four-byte set of colour values per move, so edits of
speeds only update the colours, and scrubbing or another colour mode uploads nothing.

## Machine planning

`Planning::machine`, `Planning::job` and `Planning::profile` have the settings of this part,
each in groups of its own. Studio's stages have already decided on speeds, accelerations,
retractions and the slowdown. What follows turns them into filament, time and a job.

| Stage | What it gives |
|---|---|
| **Extrusion** | the volume of each path in mm³: its cross-section times its length times the multiplier |
| **Filament** | the length of filament for these volumes, from the filament's diameter |
| **Speed** | the speed of each move, as the settings ask for it, and once more after the slowdown |
| **Motion limits** | the velocity and acceleration that the axes allow along each move |
| **Cooled motion** | how fast each move starts, runs and ends: trapezoids that slow down in time for corners and stops |
| **Layer times** | how long each layer takes, with its retractions |
| **Thermal**, **Cooling**, **Lifecycle** | targets of the heaters and fans by layer, and what the printer does at the start and the end |
| **Timing**, **Estimate** | time and material of the print. For an X1 Carbon the time is **Print time** |
| **Commands**, **Print job** | the moves with volume and retractions, and these together with the events of the machine, for any firmware |
| **Peaks** | the largest flow and average speed, for the scales of the colours, where **Timing** does not run |

The controller holds the limits of its axes. They do not lower the speeds in the listing,
only those in the motion that the app shows.

**Check spans** finds lines of bridges that end without something below. **Check islands**
looks at each object by itself for surfaces that are open, pieces that start in the air,
pieces without any line, and cantilevers. **Validation** puts both together with the limits
of the bed and the height, excluded areas and the reach of the tool, for the whole width of
each path and for travel. If several objects are printed one by one, it asks for the same
room between them as Bambu Studio: the convex outlines, one from **Outline for the print
head** for each object, have to be as far apart as the head reaches, or 4 mm if all objects
are lower than the nozzle is long. An object with a later one beside it in Y must not be
higher than the rods, any other but the last not higher than the lid, and no outline may be
on an excluded area. Bambu Studio slices no plate that fails this. It does not look at the
paths. Without a lift, one can go through a finished object, for which there is a note that
does not block a file.

Outlines are convex, so the check can flag empty space in concave parts. It does not model
the shape of the head, clips on the bed, or collisions while printing by layer. Warnings
leave the preview available. `report.machine.validation.warnings` has the object, the cause
and the first move of each, `ranked()` gives them in the order to look at them, and
`report.words(&warning)` says what is wrong and what it means. `report.machine.steps()`
interleaves motion and filament-only commands in the order of the print.

## Print jobs and G-code

For every printer but the X1 Carbon, and with **Marlin** or **Klipper** as the **Firmware**
in **Process → Global → Job**, **G-code** writes our generic listing of the **Print job**:
it heats, homes, goes to the first path, primes in place, prints, lifts and switches off.
**Startup prime** and **Park lift** belong to it, and zero skips that step. A file for the X1
Carbon uses neither: its end script has a lift of its own, which the replay checks. Changing
the dialect reuses the job.

The listing has absolute XYZ and relative E. Like Studio's, a line leaves out what stays as
it was. If a job asks for a fan or a heated bed that the firmware does not have, there are
diagnostics and no listing.

`report.gcode.as_str()` is the text. `move_for_line`, `line_for_move`, `event_for_line` and
`line_for_event` link it to the plan, with indices from zero.

**Inspection only.** The generic listing has no printer-specific procedures and no safety
certification, and no tool changes.

### G-code replay and checks

The desktop app turns on `Plan::with_replay()`. The inputs are the final listing and the
plan. No replay stage feeds the listing.

| Stage | What it does |
|---|---|
| **Listing blocks** | splits the listing where a procedure, an event or the body starts, and after at most 256 lines |
| **Parse G-code** | reads each block by itself. Equal text is one cache entry, wherever it is |
| **Replay** | follows position, modes, temperatures and fans from block to block |
| **Body replay** | pairs the lines and arcs of the body with the moves of the plan |
| **Check flow** | works out from width and height how much each path needs, compares that with the plan and the E of each line, and checks the flow limit and the speed of every wall over air |
| **Check travel** | checks each way between two paths: retraction, wipe, lift and the filament that is given back. A long way without a retraction has to be one that Studio allows |
| **Control words**, **Check limits** | compare the limits and accelerations in an X1C listing with those of the machine |
| **Hook lines**, **Check X1C** | check the printer's own procedures: leveling, waits for heaters, purge, notifications of layers, parking |
| **Check labels** | wants every path, and the way to it, inside the label of its object, so that the printer can leave out one that failed |
| **Check moves** | puts these together, and compares each replayed position, feed and amount of filament with the plan, and heaters, fans and events with the job |

Open **Slices → G-code** and select any line to see the state before and after it. A
question mark stands for a value that is not known. The arrows go to the first line of each
problem.

[`crates/gcode`](crates/gcode/src/lib.rs) is the parser with the state of the machine. It
knows linear moves, arcs with I and J, axis modes, homing, `G92`, temperatures, fans and
tools, in the meaning of Marlin or of Klipper. It keeps a command that it does not know, and
leaves the state as it was. Replay reads the conditions of the firmware in the order of the
file. **Check X1C** looks at both values of the flags that the procedures of the X1 Carbon
have. Neither predicts sensors, effects of the firmware or the AMS. A clean comparison
cannot establish that the printer will follow this path.

`report.checks()` has the counts and issues, `report.line_state(line)` the state at a line.
`flow_audit()`, `transfer_audit()`, `controller_audit()` and `x1c_audit()` have what single
checks found. [`studio-parity.md`](docs/studio-parity.md#safety-checks) says which of them
block a file, and for how many of the 107 parts they do.

## X1 Carbon

With a **Bambu Lab X1 Carbon** and **Process → Global → Job → Firmware → Profile** the
listing has the printer's own procedures, like Studio's. The app calls them scripts.
**Marlin** and **Klipper** select the generic listing in its place.

| Stage | What it gives |
|---|---|
| **Print facts**, **Leveling area** | the bounds of the paths, the layers, and the part of the bed that the printer has to probe |
| **Compile**, **Bind**, **Project**, **Expand** | the text of each [procedure](#standalone-g-code-templates), for each layer if it runs there |
| **Hook schedule** | when each procedure runs |
| **Printer commands** | what Studio writes around the layers because of the printer: exhaust fan, spaghetti detector, power loss recovery, scan of the first layer |
| **Compose** | both, together with the events of the job that they do not replace |
| **Listing** | the whole text: these and the layers, with fans and temperatures between them |
| **Viewer tags** | counts of the layers, labels, widths and arcs in the text |
| **Print time**, **G-code** | Studio's estimate of the finished listing, and the listing with its `M73 P… R…` marks |
| **Plate layout** | the contact of the parts with the bed, for the archive |

A nonempty job with one filament has this order:

1. The start of the machine and of the filament, which replace the generic heating, homing
   and priming. Then millimetres, absolute XYZ and relative E, the exhaust fan and the
   spaghetti detector (`M981 S1`).
2. For each layer the printer's `before_layer_change_gcode`, if it has one, and its layer
   change. From the second layer of an object on, the printer can recover from a power loss
   (`M1003 S1`), and if the profile asks for it, it scans the first layer (`M976 S1 P1`).
3. The time-lapse hook, before the paths of the layer. Studio always writes it, and it asks
   a flag of the printer, `timelapse_record_flag`, whether to take a picture. Without
   **Time-lapse** it is left out.
4. The end of the recovery, fans and detector, and then the end of the filament and of the
   machine.

The way from the purge line to the first path is Studio's own. It pulls the filament back,
rises by the Z hop of the profile, travels, comes down and gives the filament back. Without
a retraction at layer changes it does not rise, and the check of the listing says so.

A missing or failed procedure that the schedule needs blocks the whole listing. Paths and
**Print job** stay available. Headless callers attach `resolved.procedures` with
`Plan::with_procedures`, and set `job.overrides.time_lapse` to `Some(false)` before
`resolve` to leave out the hook. The time of the print covers the procedures as far as
Studio's estimate knows them. Nothing plans an AMS swap or a wipe tower.

### Inspecting vendor procedures

Every printer with local procedures, also those with a generic listing, has previews of them
at the bottom of **Slices → Pipeline**. The arrows beside the name switch between printer,
process and filament templates. **Source** shows the procedure, **Inputs** its values and
where they come from, **Output** and **Trace** the text, branches and reads, and **Issues**
the errors. In **Slices → G-code** a green line comes from a procedure, and **Template
source ›** opens its origin.

The adapter gives names and values as Studio does, such as the tool numbers, the flow of the
outer wall, and the bounds of the first layer with brims and the projection of the models.
`layer_num` counts the printed layers from 0, and `total_layer_count` also those above on
which nothing is printed. An unknown name, or a value that is missing, is an error of the
procedure that asks for it. `change_filament_gcode` shows a sample: it reloads the active
filament at the end of the first layer. It is not part of the print. A preview checks no
collisions.

### Local X1 Carbon G-code export

Select **Bambu Lab X1 Carbon 0.4 nozzle**, **0.20mm Standard @BBL X1C**, **Bambu PLA Basic
@BBL X1C** and **Textured PEI Plate**. Use one object with the stock settings.
**Time-lapse** can be on or off, and the infill is the grid of the preset at 45°, or
rectilinear at 0°. Slice it, then use **Preview → Slices → Export X1C G-code…** and choose a
`.gcode` name. A file that exists is only replaced after macOS has asked. The command line
does the same with the installed presets, or with the `BBL.json` in `SLICER_BBL_MANIFEST`:

```sh
cargo run --release -p plate-archive -- --export-x1c part.stl part.gcode
```

`--no-time-lapse` in front leaves out the hook. If a part has no file, the command prints
the reason in the words of the app, with the object, the layer and how often it occurs. It
checks the name of the output before it slices. It replaces no file, refuses names that end
in `.preview.gcode`, and ends with an error code. `--help` shows all options.

The same stages decide in both. **X1C profile** compares every setting with the reviewed
ones and refuses a preset that asks for something that we do not print. **Bed check** keeps
the nozzle away from the corner of the cutter and the front 14 mm, where the printer
calibrates. **Coverage** allows walls up to 19 mm and other lines up to 14 mm over air.
**Vendor policy** and **Instructions** want the procedures of Studio 02.09.02.62 and no line
that the replay cannot read. **Check preview** adds the replay and the geometry,
**Eligibility** is the decision, and **X1C file** wraps the lines in a header and verifies
that they survive unchanged. Select a blocked card to see the reason. The preview stays
available.

Lines of bridges that end without support below [do not block the
export](docs/studio-parity.md#safety-checks). The app has a note about them, and the command
line prints a warning. Of the 107 parts that we compare with Studio, 72 have a file, and it
has Studio's program, byte for byte.

**Experimental export.** The checks are made offline. [The records](docs/benchy-x1c.md) say
what was printed, with which revision, and what the printer reported.

### Offline X1 Carbon plate inspection

Without `--export-x1c` the command writes a plate without the model, for a viewer. It has
the same listing with thumbnails and metadata. **Keep it offline. Do not send it to a
printer.**

```sh
cargo run --release -p plate-archive -- part.stl part.preview.gcode.3mf
python3 scripts/check-x1c-plate.py studio.gcode part.preview.gcode.3mf
```

The second command reads the plate without the code that wrote it. `studio.gcode` is what
Studio wrote for the same part with the presets as they come, a listing or a plate. The
check looks at the 17 parts of the archive, and expects Studio's program byte for byte and
Studio's value for every setting that the archive names. Without the plate it only prints
the digests of the printer's own lines, which
[`procedures.rs`](crates/plate-archive/src/procedures.rs) expects. A new version of Studio
can need others.

`plate_archive::inspect` is the same for callers. It takes one object, and accepts other
numbers of walls and solid layers, another density and another speed of the auxiliary fan.
**Reviewed preview** hands the listing on if the printer's procedures in it are those of
Studio 02.09.02.62. **Plate thumbnails** and **Pack plate** make the archive, whose time is
that of **Estimate**. It is read again and compared before it gets its name.

## Standalone G-code templates

[`gcode-template`](crates/gcode-template/src/lib.rs) expands text in memory from explicit
inputs. Commands of the firmware are opaque text. A successful expansion says nothing about
whether a command is safe for a printer.

```rust
use gcode_template::{Context, Dialect, EvalOptions, Template};

let template = Template::compile("M104 S{temp[1]}", Dialect::BambuStudio)?;
let mut ctx = Context::default();
ctx.set_array("temp", [210, 230])?;
let bound = template.bind(&ctx.schema())?;
let inputs = bound.project(&ctx)?;
let result = inputs.evaluate_with(EvalOptions { trace: true, ..Default::default() })?;
assert_eq!(result.output, "M104 S230");
let mapping = result.trace.as_ref().unwrap().mapping_at(6).unwrap();
assert_eq!(&template.source()[mapping.source.range()], "{temp[1]}");
```

1. **Compile** once per source, dialect and language version. `dependencies()` lists the
   names in every branch.
2. **Bind** once per schema. This checks names, and whether they are arrays.
3. **Project** the values that the template can read, before the lookup in the cache. So the
   key has no unrelated settings. A computed index such as `temp[tool]` takes the whole
   array.
4. **Evaluate** if the result is not cached. Tracing records reads, branches and where each
   byte of the output comes from. An error has a code and a place in the source, and gives
   no partial text.

The language is a part of [Bambu
Studio's](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PlaceholderParser.cpp):
placeholders in square brackets, expressions, nested `if` / `elsif` / `else` / `endif`,
functions for numbers and formats, and matches with regular expressions. An index beyond an
array falls back to entry zero. Whole numbers are `i32` and wrap around, as in Studio.
Templates that use `random` need a seed. Clock fields are inputs. Limits on source, nodes,
steps and output stop a template that does too much.

## Mesh cutting

[`mesh::studio`](crates/mesh/src/studio/mod.rs) ports Studio's import and its slicer up to
closed loops. `parse_stl` reads and repairs a file like Studio: it connects edges with equal
vertices, joins open edges that are close, drops degenerate and unconnected facets, turns
facets that disagree with their neighbours, and turns the whole mesh if its volume is
negative. Holes stay open. Files with an infinite coordinate are rejected.

`slice_mesh(mesh, rise, planes)` cuts the mesh at all planes and returns `Sections`:

- `layers`, the contours in millimetres, and `omitted`, the points that these leave out,
- `rings`, Studio's loops in units of 10 nm, with their order and starts,
- `audit`, which says how many parts the mesh has, and what is wrong with it.

Chains that remain open come after the loops in `layers`, so that a view can show them, but
they are no material. To compare the port with Studio's own code, build the
[oracle](crates/mesh/oracle/build.sh) against a checkout of Studio and run
[`compare.sh`](crates/mesh/oracle/compare.sh) on any STL files.

## How the viewport is drawn

No CPU rasterizer and no texture uploads. GPUI 0.3 can composite a platform view
(`gpui::NativeView`) under its own content on macOS. The app attaches an empty `NSView`,
creates a wgpu surface on it, and presents images straight to that layer. GPUI draws the
panels, and the window server composites both.

A transparent GPUI element with `.occlude()` sits over the native view, so all mouse input
stays in GPUI. The viewport only renders again when the camera, the scene or its pixel size
changes.

## Tests and tools

```sh
cargo test --workspace
```

None of these tests needs Studio. Some also use its presets if the app is installed, or if
`SLICER_BBL_MANIFEST` names a `BBL.json`. GPU tests skip when there is no adapter.

| Tests | What they check |
|---|---|
| [`slicer/tests/studio.rs`](crates/slicer/tests/studio.rs) and its directory | the executable block of small parts and plates against listings that Studio wrote, that parts have no gaps and no line twice, the clearance of objects, and [the graph](#what-holds-today) |
| `planning.rs` | every path of the objects is printed once at its place and height and nothing in a hole. Seams, visits and copies reuse what they can, and travel is continuous |
| `transfers.rs` | which ways retract, wipe and lift, and that each retraction gives back what it pulled |
| `machine.rs`, `job.rs` | units of material, the flow limit, the order of commands, speeds on the bed; the events of the job, heaters and fans, the slowdown of short layers |
| `gcode.rs`, `replay.rs` | both print sequences as a printer reads them; that the replay follows every line, and finds procedures that leave the printer in a wrong state |
| `islands.rs`, `x1c.rs`, `composition.rs` | islands, overhangs and bridges without support; faults in procedures of the X1 Carbon; which procedure runs when |
| `profile.rs`, `flow.rs` | the volume and the shape of the bed, limits of motion; repeated layers, holes, open surfaces |
| `crates/profiles/tests` | import, inheritance and compatibility of presets, edits of a job, procedures, changes of printer and tool |
| `pipeline`, `gcode`, `gcode-template`, `mesh`, `clipper6` | layers and windows of the graph, the parser, the template language, and ports against recorded results of Studio's code |
| [`viewport/tests/render_cube.rs`](crates/viewport/tests/render_cube.rs) | rendered pixels. It writes its images to `target/test-output` |

The [comparison with Bambu Studio](docs/studio-parity.md#check-it) is a program of its own.
It slices parts with both and compares the executable part of the listings, byte for byte.
`STUDIO_DEFINED` is the [reference program](crates/studio/oracle/README.md), built from
Studio's source:

```sh
cargo run --release -p plate-archive --example studio_parity -- --settings STUDIO_DEFINED
```

| Tool | Use |
|---|---|
| `scripts/fetch-corpus.sh`, `more-studio-parts.py` | get the public parts that we compare, and make more |
| `scripts/random-studio-settings.py`, `random-studio-plates.py` | random settings and plates for the comparison |
| `scripts/compare-studio-templates.py` | compares only the lines of the printer's procedures |
| `scripts/studio-app-listings.py` | writes listings with the installed app on a Mac |
| `scripts/check-x1c-plate.py` | reads [a saved plate](#offline-x1-carbon-plate-inspection) |
| `scripts/check-x1c-islands.py` | looks for paths without support in a listing |

To see whether the safety checks are right, measure a listing of ours or of Studio without
our code:

```sh
uv run scripts/check-x1c-islands.py part.gcode
```

It reports islands that start in the air, a reach of more than 3 mm, walls of more than 19
mm and other lines of more than 14 mm over air, and moves of bridges that end without
support. It fails if something would block the export. It reads the height of each line, so
it also finds what goes on in the air above missing layers. An island without any line is
not in a listing, so it cannot find that.

To compare the desktop's export with a file of the command line, pass absolute paths. The
test slices, saves and refuses a stale preview, without the file chooser:

```sh
SLICER_TEST_STL="$PWD/part.stl" SLICER_TEST_EXPECTED_GCODE="$PWD/part.gcode" \
  cargo test -p app installed_x1c_selection_exports_only_the_current_preview
```

`cargo bench -p gcode-template --bench parse` measures the parser of templates.

## Crates

| Crate | What it has | Uses |
|---|---|---|
| `crates/clipper6` | Studio's polygon kernel: Clipper 6, `ClipperUtils` and geometry types | |
| `crates/studio` | Studio's slicing algorithms on its integer grid | clipper6 |
| `crates/mesh` | STL files, `Plate`, and the import and cutting of meshes | studio |
| `crates/pipeline` | the typed graph, fingerprints, shared work and traces | blake3, rayon |
| `crates/gcode` | line parser and the state of the machine | |
| `crates/gcode-template` | templates in the language of Bambu Studio | regex |
| `crates/slicer` | the stages, settings, checks and listings | mesh, pipeline, clipper6, studio, gcode, gcode-template, clipper2-rust |
| `crates/profiles` | presets of printers, processes and materials | mesh, slicer, studio, gcode-template |
| `crates/plate-archive` | the X1C export, offline plates, and the comparison with Studio | mesh, pipeline, profiles, slicer |
| `crates/viewport` | camera, bed, meshes and paths with wgpu | mesh, slicer, wgpu |
| `crates/app` | the desktop app, binary `slicer` | gpui, mesh, plate-archive, profiles, slicer, viewport |

## License

This workspace is licensed under the [GNU Affero General Public License, version
3](LICENSE). [`crates/studio`](crates/studio/src/lib.rs),
[`crates/clipper6`](crates/clipper6/src/lib.rs),
[`crates/mesh/src/studio`](crates/mesh/src/studio/mod.rs) and parts of `crates/slicer` are
ports of [Bambu Studio
02.09.02.62](https://github.com/bambulab/BambuStudio/tree/v02.09.02.62), derived from
PrusaSlicer by Prusa Research and Slic3r by Alessandro Ranellucci and contributors, and of
the libraries it is built with: Clipper by Angus Johnson, Boost.Polygon, ADMesh, Arachne by
Ultimaker, libnest2d, NLopt, Eigen and LLVM's libc++. Each file names its source.
[LICENSES](LICENSES/README.md) has the copyright notices and the texts of their licences.

## Build notes

* `rust-toolchain.toml` pins Rust 1.100: `gpui-macros` 0.3.0 uses `str::trim_prefix`, which
  1.99 does not have.
* `gpui_platform` needs the `font-kit` feature or no text is drawn, and `runtime_shaders` so
  it builds without Xcode's offline `metal` compiler.
* Dev profile: `opt-level = 1` for our crates, `2` for dependencies, and reduced debug info
  to keep `target/` small. Use `--release` for large parts.
* Only macOS has the viewport: `NativeView` of gpui 0.3 fails on every other platform. So
  nobody builds the app there.

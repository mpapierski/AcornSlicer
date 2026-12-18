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
| `crates/slicer` | FDM stages, per-object options, integer polygon operations and plate paths | mesh, pipeline, clipper2-rust |
| `crates/viewport` | Z-up camera, lit meshes, bed, path preview and stage inspection with 4× MSAA | wgpu, glam, slicer |
| `crates/app` | GPUI binary `slicer` with Prepare and Preview tabs, settings, Slices inspector and layer slider | gpui, gpui_platform, mesh, slicer, viewport |

## Try the slicing pipeline

1. Load a solid STL and choose **Slice plate**. **Process → Global → Strength**
   starts at **2 wall loops**, **3 top layers**, **3 bottom layers** and
   **15% sparse infill**. Click a field to type, or
   scroll over it to step. **Quality** controls first and regular layer heights
   (0.04–0.60 mm, both initially 0.20 mm).
2. In **Process → Objects**, click **Copy**. Change only the copy’s infill to
   30%. On a typical solid with room for infill, **Slices → Pipeline** shows
   that only the copy’s infill and plate assembly ran. **Reset** returns that
   field to the global setting and can reuse the original plate.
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

**Ran** means a stage computed a result. **Joined** means it shared a
calculation in progress. **Cached** means the result was ready. The summary
counts one mesh cut per object, one request per layer for each processing
stage, and one plate assembly. Fill area and wall paths are two outputs of
one wall stage. The three areas show the outputs of **Split fill**. Inspecting
them or changing layers never runs a stage.

## How slicing works

`slicer::Slicer::plan` builds an immutable graph of typed Rust ports for the
visible objects. `Slicer::slice` evaluates its plate output. The report retains
typed intermediate results and a trace for each stage.

```text
per object    mesh + Z + layer heights → batched contours

per layer     contours → regions
                           ├─ wall count → walls ──→ wall paths
                           │                 └─ fill area ─┐
                           ├─ look above → top mask ───────┤
                           └─ look below → bottom mask ────┤
                                                           ↓
                                                      split fill
                                             ┌─────────┬─────────┐
                                          top area  bottom area  sparse area
                                             ↓         ↓          ↓ + density
                                          top skin  bottom skin  infill

plate         four path roles + instance IDs + XY offsets + schedule → plate paths
```

The slicer rounds local XY to integer micrometres, unions closed contours
using positive winding and offsets each region inward. With a fixed 0.45 mm
line width, the first two wall centre lines lie 0.225 mm and 0.675 mm from
the boundary. The remaining area starts at 0.90 mm. Offsets expand holes,
and walls stop where the feature disappears. Open contours are flagged
and visible in the Contours node, but excluded from regions. Rectilinear
infill alternates X and Y each layer. At 15%, the nominal pitch is 3 mm.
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
and use a pitch of at most 0.45 mm. Each area has its own fingerprint.
Only a change in its geometry or path settings requires new lines. A
density edit leaves both masks and both solid path generators reusable.

This milestone produces preview paths. It leaves out thin-wall and gap
recovery, bridge planning, supports, travel, print ordering and G-code
emission. A patch narrower than a line may have no path. The plate
retains local wall loops, separate open segments for each fill role and instance
transforms for a future motion planner.

Each stage’s cache key hashes its Rust type, algorithm version, effective
settings and input content. Infill consumes the remaining area’s fingerprint,
so changing wall count only invalidates infill if that area changes. XY
translation affects assembly alone. Separate instances with identical inputs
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

- `map` runs a typed stage. `select` exposes one of its outputs. `zip` pairs
  inputs with matching physical schedules.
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
With a GPU, `crates/viewport/tests/render_cube.rs` checks rendered pixels
for both the whole preview and isolated stages. It writes images including
`target/test-output/paths.png`. GPU tests skip when no adapter is available.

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

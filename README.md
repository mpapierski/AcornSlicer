# Experimental slicer

A 3D-printing slicer UI experiment: Rust, [GPUI](https://gpui.rs) 0.3 for the
interface, wgpu (Metal) for a hardware-rendered plate viewport.

![screenshot](docs/screenshot.jpg)

(The screenshot shows an earlier layout.)

## Crates

| crate | what | deps |
|---|---|---|
| `crates/mesh` | binary + ASCII STL parser, `Aabb`, `Plate` scene (drop to z=0, grid arrange, ray pick), planar slicer (`slice_plate`) | none (wasm-friendly) |
| `crates/viewport` | `OrbitCamera` (Z-up), `Renderer`: wgpu pipelines for lit meshes, bed fill + grid, selection highlight, slice preview (layer walls + current-layer outline), 4× MSAA, depth. Renders into any `wgpu::TextureView`. | wgpu, glam |
| `crates/app` | GPUI binary `slicer`: slicer-style layout (Prepare/Preview tabs, Slice plate, folding Printer/Process sidebar that resizes and hides, tool and view strips over the viewport, vertical layer slider), file dialog, drag and drop | gpui, gpui_platform |

## Slicing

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

In the app, **Prepare** shows the meshes and **Preview** shows the slices:
each contour edge is drawn as a one-layer-tall wall in the object's colour,
the top visible layer is highlighted, and the slider (or ↑/↓, Shift for ×10,
Home/End, `1`/`2` to switch modes) picks how many layers are shown. Slicing,
building the preview geometry and uploading it into GPU buffers all run on a
background thread whenever the plate or the options change while Preview is
open (edits wait 120 ms, so a burst of clicks starts one job; a superseded
job stops early). On Macs with shared CPU/GPU memory the vertices are
written straight into the vertex buffers, with no staging copy and nothing
submitted from the worker; elsewhere wgpu stages them and the UI thread
sends them on. The buffers hold 8 MiB each, so creating one never holds up
a frame for long (wgpu clears new buffers under a lock that presenting
also takes). The UI thread only swaps the finished buffers in (the ones
replaced are freed on a worker, since freeing a few hundred buffers takes
long enough to stall a frame), and no CPU copy of the vertices is kept. A
job cancelled while uploading stops between buffers. Memory the GPU is
still using when a frame or a preview is let go is reclaimed by polling
every 50 ms until the GPU has finished with it, so it comes back while the
app sits idle too; nothing ever waits on the GPU. After a lost GPU (driver
reset, eGPU unplugged) nothing panics: the viewport just stops drawing. Stale slices stay on screen with a "Re-slicing…" badge
until the new ones land; slices made stale while in Prepare are freed, and
Preview comes back to the same height afterwards. If a model needs more
than 1 GiB of preview walls, the top layers are left out and the Slices
summary says so. The sidebar's Process › Quality tab edits layer height
(0.04–0.60 mm, default 0.20) and initial layer height, and Printer edits
the bed size: click a field to type a value, or scroll over it to step.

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

`crates/viewport/tests/render_cube.rs` renders a cube with the real pipelines
into an offscreen texture, reads it back and writes
`target/test-output/cube.png`, then checks the pixels.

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

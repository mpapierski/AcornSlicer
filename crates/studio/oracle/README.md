# Studio oracle

A headless program around the untouched slicing code of Bambu Studio
v02.09.02.62. It slices STLs with the
configuration recorded in a Studio listing, writes Studio's G-code, and dumps
the intermediate state of every step as JSON lines. Ports are compared with
these dumps by equality.

| Program | Sources | Use |
|---|---|---|
| `build/studio-oracle` | tag + `patches/oracle.patch` (inserted dump calls only) | the reference |
| `build/studio-pristine` | tag, no edits | shows that the dump calls change nothing |
| `build/studio-defined` | `studio-oracle` + `patches/defined.patch` | the same slicer without its two reads of freed memory and with a fixed result for a number too large for its type; repeatable |
| `build/studio-kernel` | tag, with the `FillFloatingConcentric.cpp` of `studio-defined` | single functions over stdin and stdout |

## Build

`$REPO` is a checkout of [the tag](https://github.com/bambulab/BambuStudio/tree/v02.09.02.62).
Copy this directory to where 2 GB fit and run there:

```sh
mkdir -p ../studio-src && ln -s $REPO ../studio-src/repo
./fetch-deps.sh                      # official archives, SHA-256 checked, into dl/
JOBS=4 ./build-deps.sh               # static libraries into deps/install
rsync -a ../studio-src/repo/src/ src/
python3 gen-sources.py ../studio-src/repo/src/libslic3r/CMakeLists.txt > sources.txt
cmake -S . -B build -G Ninja
ninja -C build -j4
```

### Patched files

`src/` is a copy and stays identical to the tag. `patched/` and `defined/` hold
full copies of the files that differ, relative to `src/libslic3r`. Make them
from the patches before the build:

```sh
apply() { # patch from to
    grep '^+++ ' patches/$1.patch | sed 's|.*/src/libslic3r/||' | while read -r f; do
        mkdir -p "$3/$(dirname "$f")" && cp "$2/$f" "$3/$f"
    done
    patch -d $3 -p3 < patches/$1.patch
}
apply oracle src/libslic3r patched
apply defined patched defined
```

`./make-patch.sh` derives `patches/*.patch` from them again. Their objects are
linked in place of the archive's.

Built with Command Line Tools clang 21 against the MacOSX26.5 SDK (the SDK
recorded in the installed app), arm64, deployment target 11.0, and the tag's
flags: `-O3 -DNDEBUG -fsigned-char`, C++17, `-fno-vectorize` for
`PrintConfig.cpp` and `PresetBundle.cpp`, clang's default FMA contraction.
Boost 1.84.0, oneTBB 2021.5.0, NLopt 2.5.0, CGAL 5.4 with the tag's patch, cereal
1.3.0 and bambulab/libnoise 1.0.0 are the versions `deps/` pins. GMP (exact
integers for CGAL), libcrypto (MD5) and libpng come from Homebrew.

### On Linux

The references come from the build above. One for x86-64 Linux is good for
comparisons between our program and Studio on the same machine, as both then
take the functions of its C library, whose sines can differ from Apple's in the
last bit. The [`Dockerfile`](Dockerfile) has clang 21 and libc++, whose `sort`
decides ties. One command does everything above with it, from the download of the
source on, but builds only `studio-defined`:

```sh
./build-linux.sh DIR
```

It leaves `DIR/studio-defined` and Studio's presets in `DIR/profiles`. The
[checks on GitHub](../../../docs/studio-parity.md#in-ci) use both. For the other
programs, run `ninja -C build` in `DIR/work/oracle` with the same image:

```sh
docker run --rm -u "$(id -u):$(id -g)" -v "$PWD:$PWD" -w "$PWD" studio-oracle ninja -C build
```

Everything that decides what Studio prints has a fixed version, so that a new
build gives the same listings:

| What | Where | How |
|---|---|---|
| Studio's source, version and presets | `fetch-source.sh` | the commit of v02.09.02.62. Git checks the files against it |
| Its libraries | `fetch-deps.sh` | version and SHA-256 |
| Linux and its C library | `Dockerfile` | digest of the image |
| clang and libc++ | `Dockerfile` | version of the package. Without that package the build fails |

GMP, libcrypto and libpng are Ubuntu's latest, since they cannot change a listing.
The comparison tool names Studio's version and that of its presets once more, and
fails if the program or the presets have another. To move to another Studio, change
the commit and these two.

`CMakeLists.txt` makes the slicer compute like on arm64: clang fuses the same
operations, Eigen adds four floats in the same order and only fuses vectors, not
the single numbers left over, and in Clipper a number too large for an integer
becomes the largest one, where x86 takes the smallest. One more such number is in
`patches/defined.patch`: if the sides of a corner lie on each other, Studio looks
for the seam up to kilometres away, and on a Mac keeps the low 32 bits of the place.

With these, our program and this Studio are equal on Linux wherever they are on a
Mac: for all parts, settings and plates that
[we compare](../../../docs/studio-parity.md#state). A sine of the C library can
still differ in the last bit from Apple's, as in the angle of an arc. So a listing
from Linux can have another last digit than one from a Mac, as five parts of the
corpus do. Always compare both programs on the same machine.

## Run

```sh
build/studio-oracle --config LISTING.gcode --gcode out.gcode \
    --dump out.jsonl --steps lslices,perimeters --layers 1-20 part.stl
```

`--config` takes any Studio listing (its `CONFIG_BLOCK` is loaded with Studio's
own loader; here the case's `app.gcode`). `--steps` and `--layers` are
optional. Layers count from 0 and equal `Layer::id()`. `--threads N` limits TBB;
**use `--threads 1` when comparing a port** (see Repeatability). `--offset X,Y`
skips the arranger. `--allow-rotations 1` is Studio's flag; every fixture,
3DBenchy included, was sliced with 0. The placement goes to stderr.

A plate of several parts takes all their models, each with an `--offset` of its
own, in the order in which Studio would load them:
`joint.stl --offset 80.5,120 shelf.stl --offset 140,120.25`. The offsets are
where the origins of the files go. The parts become objects of one model as in
Studio's own command line, so their labels have the numbers that it gives them.
Those go to stderr, too.

With the [parity corpus](../../../docs/studio-parity.md#check-it):

```sh
python3 corpus.py references CORPUS              # studio-defined still gives the references
python3 corpus.py app CORPUS                     # the references against the installed app
python3 corpus.py dumps CORPUS dumps             # the input of ../examples/parity.rs
python3 first-difference.py a.jsonl b.jsonl      # first differing value per step
```

Every command of `corpus.py` needs the listing of the installed app, `app.gcode`, of each
case, as its settings come from there.
[`scripts/studio-app-listings.py CORPUS`](../../../scripts/studio-app-listings.py) writes the
missing ones with Bambu Studio on a Mac.

## Repeatability

`studio-defined` with one thread repeats every listing byte for byte. For 90 of
the 107 cases it is that of the installed app. In the other 17 the app reads
freed memory in shells of more than 128 points, or its threads chain the
triangles of a section in another order, and it differs from itself from run to
run. `studio-defined` replaces the first with a fixed value.

Two options of `studio-defined` give what another run of Studio could have
given: `--flip-loops LAYER:LOOP,...` inverts what the freed memory said about
these loops, and `--schedule SEED` slices the triangles in another order.

## Dump schema

One object per line, ordered by layer within a step:

```json
{"step":"perimeters","layer":3,"region":0,"type":"fill_surfaces","data":...}
```

`layer` and `region` are -1 for records of the whole object. Coordinates are raw
`coord_t` (1 mm = 100000 units), centred on the object as Studio slices it.
Doubles are printed with 17 significant digits and floats with 9, so both read
back exactly; non-finite values are `null`.

- point `[x,y]`; polygon and polyline `[[x,y],...]`; ExPolygon `[contour,hole,...]`
- surface `{"surface_type","thickness","thickness_layers","bridge_angle","extra_perimeters","counter_circle_compensation","holes_circle_compensation","expolygon"}`
- extrusions nest as in Studio: `{"kind":"collection","no_sort","cooling_node","entities"}`, `{"kind":"loop","loop_role","customize_flag","cooling_node","paths"}`, `{"kind":"multipath",...,"paths"}`, `{"kind":"path","role","mm3_per_mm","width","height","overhang_degree","curve_degree","smooth_speed","no_extrusion","can_reverse","customize_flag","cooling_node","slope","points","fitting"}`
- `fitting` is the `PathFittingData` list: `{"start","end","type","arc"}` with point indices and, for arcs, centre, radius, length, angles and end points

Steps in execution order:

| Step | Types | Taken |
|---|---|---|
| `object` | object | name, bounding box, centre offset, instance shift |
| `layers` | layer | `print_z`, `slice_z`, `height` |
| `its` | mesh | vertices and indices after import and repair, and the slicing transform |
| `slice_lines` | intersection_lines | `[a,b,a_id,b_id,edge_a_id,edge_b_id,edge_type,flags]`, before chaining |
| `slice_loops` | polygons | `make_loops()` |
| `slices_closed` | expolygons | `make_expolygons()`: closing radius, resolution |
| `region_slices` | surfaces | region slices before the XY and elephant foot compensation |
| `elephant_foot` | surfaces, lslices | end of `slice_volumes()` |
| `fix_slicing_errors` | surfaces, lslices | |
| `lslices` | expolygons | after `groupingVolumesForBrim()`, the final `lslices` |
| `perimeters` | slices, perimeters, thin_fills, fill_surfaces, fill_expolygons, fill_no_overlap | end of `make_perimeters()` |
| `detect_surfaces_type` | slices, fill_surfaces | after the substep of `prepare_infill()` with that name, |
| `prepare_fill_surfaces`, `discover_vertical_shells`, `process_external_surfaces`, `discover_horizontal_shells`, `clip_fill_surfaces`, `bridge_over_infill`, `combine_adaptive_infill`, `combine_infill`, `discover_sub_top_surfaces` | fill_surfaces | likewise, in Studio's order |
| `surface_fills` | surface_fill, floating_lower | `group_fills()` with all `SurfaceFillParams`; the lower areas given to floating shells |
| `fills` | fills | end of `make_fills()` |
| `floating_loops` | loop | each floating shell: `points`, `closed`, `self_intersect` |
| `brim` | brim, skirt, first_layer_convex_hull_points | |
| `simplify_wall`, `simplify_infill` | perimeters, fills | after arc fitting |
| `seam_samples` | visibility_samples | `[position,normal,visibility]` |
| `seam_candidates`, `seam_scores`, `seam_picked`, `seam_aligned`, `seam_scarf` | seams | perimeters and candidates after gathering and visibility, overhang and embedding, picking, alignment, and the scarf filter |
| `visit` | island, infill_order | `process_layer()`: islands in order; position and order of the chained infill collections |
| `seam_placed` | loop | each wall loop after `place_seam()` |
| `extrude` | path | every path given to `_extrude()`, in print order, with the last position |

Studio runs `discover_vertical_shells()` before `process_external_surfaces()`.
The last three steps are written while G-code is generated, sorted by layer.

## Kernel

`studio-kernel` answers one JSON request per line; any argument lists the operations.

```sh
echo '{"id":1,"op":"offset_ex","subject":{"expolygons":[[[[0,0],[100000,0],[100000,100000],[0,100000]]]]},"delta":-4200}' | build/studio-kernel
```

A region is `{"polygons":[...]}` or `{"expolygons":[...]}`; the key selects
Studio's overload, which matters because they do not share an implementation.
`join` is `miter`, `round` or `square`; `miter_limit`, `safety` and `fill`
default to Studio's defaults. `clipper` and `clipper_offset` reach the classes
of `clipper.cpp` without the wrappers. `fill` does what `Layer::make_fills()`
does for one expolygon.

## Stubs

Left out of the build, because this configuration cannot reach them. Every stand-in
in `stubs/unreachable.cpp` prints its name and aborts, except the first:

- `LogSinkBackend::is_consuming_on_this_thread()` returns false, Studio's answer
  while no encrypted log file is open. The rest of `LogSink.cpp` aborts.
- `Format/STEP.cpp` (OCCT): `Step`'s constructor, destructor, `load`, `mesh`.
- `Format/AssimpImport.cpp`: `load_assimp_textured_model`.
- `MeshBoolean.cpp`: `cgal::segment`, `mcut::make_boolean`.
- `SLA/IndexedMesh.cpp`: constructor, destructor, `query_ray_hit`.
- nanosvg: `nsvgParse`, `nsvgParseFromFile`, `nsvgDelete`.

Not linked and not referenced: `Format/svg.cpp`, `Shape/TextShape.cpp`,
`TexturePainting.cpp`, `TextureToColor/*`, `ObjColorUtils.cpp`, `CutSurface.cpp`,
`SLAPrint*.cpp`, `Format/SL1.cpp`, `SLA/*`. `stubs/include` holds empty OCCT and
wxWidgets declarations that headers mention.

`driver/oracle.cpp` is not Studio code. It repeats `CLI::run` for one STL, one
filament and one plate, and the plate geometry of `PartPlate.cpp`.

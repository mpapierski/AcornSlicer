# Bambu Studio parity

## Goal

**Port the Bambu Studio 02.09.02.62 algorithms that our fixtures reach
onto our typed, per-layer DAG, so that for each of those fixtures we write
the same program for the printer as Studio, byte for byte.**

The program is the executable block of the G-code file, with its comments and
progress marks. The header and the list of settings around it are our own.
The DAG keeps its [promises](#check-the-graph): the same output every time,
and after an edit only the necessary work.

Parity is the result of faithful ports. We do not search for changes that
lower a difference. The unit of progress is a ported algorithm.

## Scope

**Fixtures.** 3DBenchy and the 106 frozen controls of the
[cross-model validation](x1c-validation.md#protocol). Each has a Studio
listing with a recorded digest. Models that trip one of our geometry
warnings count like any other.

**Configuration.** All 107 listings carry the same 618 Studio settings:
X1 Carbon, 0.4 mm nozzle, 0.20 mm Standard, Bambu PLA Basic, textured PEI,
two Classic walls, inner wall first, 15% zig-zag sparse infill at 0°,
aligned seams, arc fitting, automatic brim and no support. An algorithm is
in scope if this configuration reaches it. Arachne perimeters, supports,
scarf seams and multiple filaments are out of scope. Arachne is in scope
where Studio uses it to fill narrow solids.

**Source.** The tag
[v02.09.02.62](https://github.com/bambulab/BambuStudio/tree/v02.09.02.62)
is the specification. Where a listing and our reading of the source
disagree, the listing shows that we misread the source.

## What counts as a port

1. **The same algorithm.** Keep Studio's order of operations, constants,
   coordinate scale, rounding, sort keys and tie-breaks. Read the whole
   function, including what it calls.
2. **The same inputs.** A stage reads the entity that Studio's function
   reads, as it was at that point in Studio's sequence. A projection or a
   coarser copy is a deviation.
3. **A DAG stage.** Inputs are explicit and typed. The settings that affect
   the result are in the cache key and the version changes with the
   algorithm. An unrelated edit reuses the stage. Geometry, routing,
   machine policy and G-code stay separate, and **Slices** can show the
   result.
4. **Equality with Studio.** Give the stage the input Studio had and
   compare its output with Studio's own. The reference is the pinned source
   compiled natively, or coordinates in a listing. A mismatch is a bug, not
   a rate.
5. **A ledger entry.** Update the [port ledger](studio-ledger.md) with the
   Studio functions, our stage and every difference that remains, with its
   reason.

### What does not count

- Tuning a constant, a tolerance or a tie-break against the fixtures.
- Keeping or dropping a port because of its effect on a metric.
- Branches for a particular model, or paths copied from a listing.
- Our own heuristic where Studio has an algorithm.

A faithful port can make a number worse while a neighbouring step still
differs. Keep the port, record the change and port the neighbour.

## Safety checks

The checks for islands, cantilevers, long lines over air, wall deviation,
clearance and replay stay in place and still block export. They report on
the geometry. They should not reshape it. Where one of our stages trims,
moves or rejects a Studio result to satisfy a check, the ledger lists it as
a deviation with the reason **gate**.

The check for bridge landings only warns. Studio itself ends lines of bridges
beyond their support, and a file with its paths has to have them. The app and
the command line say how many moves have such an end.

Studio does not make these checks, and some of its paths fail them. With the
stock preset, 72 of the 107 fixtures pass the X1C export with **Studio**, 18 of
them with a warning of bridges, the Benchy among them. Each of the 72 files has
the executable block of Studio, byte for byte. The other 35 are blocked: 14
have a wall of more than 19 mm or a line of more than 14 mm over air, 10 a
cantilever of more than 3 mm, 8 a region too small for a path and 3 a part that
starts in the air. 66 pass with **Shorter travel**.

## State

**All 107 fixtures are equal, byte for byte.** `crates/clipper6` has Studio's
polygon kernel and `crates/studio` its slicing algorithms, both on Studio's
integer grid. `crates/slicer/src/native` runs them as stages. They make the
paths when **Path order** is **Studio**, the default for imported Bambu
processes, and every object uses settings that the ports cover. The
[port ledger](studio-ledger.md) lists each port and what is left.

Studio always writes the printer's time-lapse hook, 13 lines for each layer. The
printer skips it unless it records, which is a choice at the start of a print,
like **Timelapse** in the window that sends a plate from Studio. We write it,
too, also into exported files, unless **Time-lapse** is off.

The ports have never been fitted to the fixtures, so other models have to be equal
as well.

### Other parts

[`scripts/fetch-corpus.sh`](#check-it) makes 1,152 more, always the same ones:

| Parts | |
|---|---:|
| Models in Studio's repository, from its calibration prints and tests | 34 |
| Shapes at the limits of a nozzle: needles, necks, thin walls, gaps, nested and inverted solids, and one of 230 × 230 mm | 118 |
| These models and the public parts of the corpus, turned, tilted, laid on another side or stretched at random | 1,000 |

Studio refuses to slice 46 of them. **The other 1,106 are equal, byte for byte**, with
the presets as they come and with the settings of the corpus. With five other seeds of
`scripts/more-studio-parts.py`, which makes them, 4,775 more parts were equal, too, and
before that 944 made from all 107 parts of the corpus.

### Other settings

Nor are the ports fitted to the configuration. They read Studio's settings, so
other ones have to give Studio's listings, too. We [compare](#check-it) 793 of
them on six small parts:

- every process and material that Studio has for the X1 Carbon, with each of its
  nozzles,
- 175 edits of our options, from the number of walls to the type of the plate.
  Those that an object can have for itself are also set for the object alone,
- 252 edits of Studio's presets, which then pass through the import. 168 of them
  are Studio's half of the edits above.

**788 are equal, byte for byte.** The other five do not get as far: our checks
refuse to retract as fast as SUNLU Wood PLA wants to, with any of three nozzles,
and to travel on the first layer with an acceleration of 0. 22 of the edits have
infill of another pattern, density or direction. Those are equal for all 107
parts of the corpus, too.

75 random combinations of such edits were compared on six parts and two plates
each, every time other ones of all these parts. 74 are equal, byte for byte, and
our checks refuse the other one, again for SUNLU Wood PLA.

Most of Studio's processes have a grid at 45° for sparse infill, and the
fixtures were made with lines along the axes. The import takes the infill of the
preset, so these lines are an edit of our options in the comparison with the
fixtures. **With the grid of the preset the 107 parts are equal, too.** The
comparisons of other presets have the infill of these, such as the gyroids at 45°
of the High Quality processes.

Settings without a port are not part of this. The import
[names](studio-ledger.md#not-ported) those that change what Studio prints, and
the numbers that it has to round.

### Several parts

On a plate with more parts, printed by layer, Studio finds a new order for the
objects of each layer. It also labels them, so that the printer can leave out one
that failed. We do the same, and **Check labels** makes sure that every path, and
the way to it, is inside the label of its object.

**160 of 160 random plates are equal, byte for byte.** Each has two to five small
parts at random places: 60 plates have parts of the corpus, and 100 have others,
too. Two more plates are equal with the same 788 of the 793 settings.

The places are given, because Studio's arranger is
[ported for a single part only](studio-ledger.md#differences-that-remain).

### Check it

```sh
cargo run --release -p plate-archive --example studio_parity -- CORPUS
```

slices all 107 parts and compares the executable part of each listing with
Studio's, byte for byte: commands, comments and progress. It lists the cases
that differ and fails if there are any. `--only NAME` picks cases and
`--write DIR` saves both sides for `diff`.

`CORPUS/cases/NAME` has `part.stl`, `app.gcode`, which the installed Bambu
Studio wrote, and `reference.gcode`. Most models are not ours to publish, so the
corpus is not part of the repository. In its directory
`shasum -a 256 -c docs/studio-corpus.sha256` verifies a copy.

```sh
scripts/fetch-corpus.sh DIR
```

gets the `part.stl` of the 53 parts that are public, and in `DIR/more` the [1,152
others](#other-parts). That is enough for the sweep below. In
`crates/plate-archive/examples/studio_parity`, `models` has the 26 that we made, and
`models.txt` says where the script downloads the other 27: from Studio's repository,
Printables, Bambu Lab's wiki and the repository of 3DBenchy. The script only accepts
the files that the corpus has.

**The reference** is written by `studio-defined`, a build of the pinned source
that repeats every listing byte for byte. Studio itself does not: it reads
memory that it has freed. For 90 of the 107 cases the reference is what the
installed app wrote. The [oracle](../crates/studio/oracle/README.md) has the
patches, the build and `corpus.py`, which checks both statements.

```sh
cargo run --release -p plate-archive --example studio_parity -- --settings STUDIO_DEFINED
```

makes the sweep over [other settings](#other-settings) with six small parts of
our own. `STUDIO_DEFINED` is the program that wrote the reference, or
[the same one built for Linux](../crates/studio/oracle/README.md#on-linux) if
this runs there. `CORPUS --parts A,B` takes parts of the corpus, and `--parts all`
all of them. With `--spread` each setting gets one of the parts. `--only` picks
settings by a part of their name, and `--write DIR` saves both listings of each
print that differs.

Every print goes through the X1C export of the app, and a file that this gives
has to have Studio's executable block, too. Three files in
`crates/plate-archive/examples/studio_parity` say what to expect:

| File | Content |
|---|---|
| `settings.txt` | the edits |
| `refused.txt` | the settings that our checks refuse, and why |
| `exports.txt` | what the export says to each part with the presets as they come and with the settings of the corpus: that there is a file, with what warning, or why not. The export has no file for any other setting |

Besides a difference, these make the sweep fail:

- Our checks or the export refuse something else, or let something of these
  through. If a change of the checks is meant to do that, change the files with it.
  `--write DIR` saves the new `exports.txt`.
- Studio refuses to slice something.
- We do not offer the same presets for the X1 Carbon as Studio.
- An option or a type of plate has no edit, or a setting that the import reads has
  the same value everywhere. Two lists in `settings.rs` name the exceptions: what
  Studio does not have, what has no port and what describes the machine.
- An edit changes nothing in Studio's listings of our small parts, so that nobody
  would notice if we ignored it.

```sh
scripts/random-studio-settings.py SEED COUNT > FILE
cargo run --release -p plate-archive --example studio_parity -- CORPUS --settings STUDIO_DEFINED --edits FILE --parts A,B --explore
```

compares combinations of two to seven random settings in place of those edits.
With `--explore`, what Studio refuses to slice is counted apart, and `exports.txt`
does not matter. The script gives them as our options and as Studio's. With
`--presets` it gives only Studio's, which then pass through our import, and with
`--bases BBL.json` each combination edits another nozzle, process and material for
the X1 Carbon.

```sh
scripts/random-studio-plates.py CORPUS SEED COUNT > FILE
cargo run --release -p plate-archive --example studio_parity -- CORPUS --settings STUDIO_DEFINED --only Corpus --plates FILE --explore
```

compares [plates of two to five parts](#several-parts). A line of the file has
the names of the parts and where the origin of each goes:
`joint@80.5,120 shelf@140,120.25`. With `--edits` each plate is also printed with
those settings. `plates.txt`, next to `settings.txt`, has 60 plates with public parts
of the corpus.

`scripts/compare-studio-templates.py DIR` compares only the lines that the
printer's G-code templates give, in the listings that `--write DIR` saved. It
expects all 221,627 of them to be the same and leaves out the progress of the
time estimator.

`crates/slicer/tests/studio.rs` slices three small parts of our own and a plate
with three objects, and expects what Studio wrote for them. For two of the parts
and the plate, with short templates, that is the whole executable block. One also
has the sparse infill of a grid and of gyroids.

`crates/studio/examples/parity.rs` gives each algorithm the state that
Studio had and compares the results bit by bit. It reads the dumps that
`corpus.py dumps` writes.

```sh
cargo run --release -p studio --example estimate -- CORPUS
```

estimates the times of the 107 listings and compares the marks with Studio's.

### In CI

`.github/workflows/studio-parity.yml` makes these comparisons on GitHub for each
push to `master` and each pull request, and fails if anything differs:

| Job | Compares |
|---|---|
| Options | all presets and edits of the sweep, with our six small parts |
| Corpus, every part | the 53 public parts with the presets as they come and with the settings of the corpus |
| Corpus, every option | all presets and edits again, each with one of the public parts |
| Corpus, several parts | the 60 plates of `plates.txt` with the presets as they come and with the settings of the corpus |
| Corpus, more parts | the [1,152 others](#other-parts), also with both. Studio has to refuse 46, no more and no fewer |
| Tests | the tests of the workspace. Some have listings of Studio that were recorded on a Mac. Those of the app run on a Mac |

Studio is [built from its source](../crates/studio/oracle/README.md#on-linux) for
that, always v02.09.02.62 with the same compiler and libraries. It takes about 12
minutes with four CPUs, and the cache of GitHub's actions keeps it.
It is only built again after a change in `crates/studio/oracle`, once in the pull
request and once in `master`, or if there was no run for a week. The presets come
from the same commit. They are those of the installed app, byte for byte.

`fetch-corpus.sh` gets the models. They are kept in the cache, too, so that their
authors' sites are only asked after a change of the list or of the scripts that get
and make the parts, or a week without a run. If a model is gone or has changed, the
job fails and names the page it came from. The other 54 parts of the corpus are only
compared [by hand](#check-it).

Logs are public, and some licences do not allow publishing what is made of a model.
With `--private`, the jobs of the corpus name the part, the setting and the number of
lines that differ, but quote no G-code, and they upload nothing. If an option differs
with one of the six small parts, both listings are attached to the run.

### Check the graph

```sh
cargo run --release -p plate-archive --example studio_parity -- CORPUS --architecture
```

checks what the graph of stages promises, for all parts or those of `--only`.
It slices them with the stock preset and its grid, and does not read Studio's
listings. It fails if one of these does not hold:

- The listing and the key and output of every stage are the same with 1, 3
  and all threads, and in a fresh process.
- After an edit, reused and recomputed stages together equal a cold slice.
  Undoing the edit recomputes nothing. The edits are 22 settings, a box
  added to the mesh and a move of one of two parts.
- The move runs none of the stages that make the paths of a part.
- A stage only runs after an edit if something before it gave another output,
  or if it declares that it reads the setting.
- No stage gives the same output again because of a setting that its layer does
  not need.

For the last point the tool looks at every run that was not reused and gave
the same output as before the edit. If a stage before it gave another output,
the run is legitimate: the graph compares contents, and here they changed. If
not, or if the input has the same fingerprint, only settings can have changed
the key. A stage for a whole object or plate may do that. The table names these stages for each edit. A run for
one layer may do it only with the settings below, which
`crates/slicer/tests/studio/exceptions.rs` lists for the checks. In each case
the setting takes part in the work, and only the result tells that it made no
difference:

| Stage | Settings | What only the run finds out |
|---|---|---|
| Print order, Travel moves, Path speeds, Layer G-code, Part fan | all that they read | whether a layer needs the setting: cooling, for example, has to add up the time of a layer to compare it with the shortest |
| Slice closing | closing radius | whether a layer has gaps to close |
| Footprint | first layer height, elephant foot | how much of the first layer is wide enough to shrink |
| External walls | thin walls, wall resolution | whether an island has thin parts, or points to remove |
| Open tops | area threshold | whether the layer above leaves something open |
| Classic walls | number of walls, single walls on the first layer and on top, speed of gap fill and of overhangs, infill, wall resolution | whether another wall fits, and whether walls overhang or leave gaps |
| Inside walls | shortest gap fill, infill overlap, wall resolution | whether a short gap would get a line, and whether the area for infill has room for the overlap |
| Arc fitting | wall resolution | whether other points make other arcs |
| Surface types | top and bottom layers | whether the layer has such surfaces, once there are shells or none |
| Vertical shells | top and bottom layers, smallest sparse area, infill | whether another layer within reach covers less than the others, and whether a small area was solid anyway |
| External surfaces | number of walls | whether the surfaces meet below the walls |
| Bridge candidates | infill | whether solid infill needs a bridge over the infill below, which holds it at 100% |
| Infill below bridges | infill, infill direction, patterns of top, bottom and the layer below the top | whether the area below has room for lines that a bridge can hold on to, and whether another order of the areas changes them |
| Fill groups | patterns of top, bottom and the layer below the top | whether an area of that kind has the pattern in any case |
| Fills | infill direction | whether an area has room for lines |

Classic walls go through all steps for single walls on top even on a layer
that is covered everywhere. Clipper can give the same loop back with another
first point, and the seam depends on it. The walls do not read the area
threshold, but the areas that **Open tops** finds with it.

Edits of line widths are not part of this. A layer reads its widths before it
is known whether they make a difference.

All of it holds for the 107 parts. In the median an edit of a speed, an
acceleration, a retraction or the seam costs 3 to 12% of the work of a cold
slice, and one of infill, walls or shells up to 26%, each 0.1 to 0.3 s. Four top
layers in place of five cost nothing, as their thickness asks for five anyway.
The move costs 11% and the box in the mesh 68%. The tool gives the cache 3 GiB,
so that it holds two edits of the largest part.

With `--every-setting` the tool changes each number among the settings instead,
to another value and to zero. It starts from the standard configuration, 0%
infill, gyroids, lines along the axes, no top layers, no hops and no default
acceleration. These are almost 1,200 edits for each part, and hours for a large
one. So we ran it for 28 small parts, 24 of them from the corpus, and all of
them keep the promises. A layer height of 0 gives a tall part more layers than
this cache can hold, so the tool names that edit and leaves it out.

`crates/slicer/tests/studio/architecture.rs` makes these checks on a small
part, without the fresh process and the mesh edit.

## Done

The goal is reached when all of these hold.

1. Every port in the [ledger](studio-ledger.md) equals Studio, and each
   difference that remains there has been accepted. No step of ours without
   a counterpart in Studio alters a path.
2. The executable block of all 107 fixtures equals the reference, byte for
   byte.
3. The graph keeps its promises on all of them.

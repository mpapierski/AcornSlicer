# Bambu Studio parity

## Goal

**Port the Bambu Studio 02.09.02.62 algorithms that our fixtures reach
onto our typed, per-layer DAG, so that for each of those fixtures we write
the same program for the printer as Studio, byte for byte.**

Other settings than those of the fixtures count as well, as far as Studio has
them and the ports [cover them](#scope).

The program is the executable block of the G-code file, with its comments and
progress marks. The header and the list of settings around it are our own.
The DAG keeps its [promises](#check-the-graph): the same output every time,
and after an edit only the necessary work.

Parity is the result of faithful ports. We do not search for changes that
lower a difference. The unit of progress is a ported algorithm.

## Scope

**Fixtures.** 3DBenchy and [106 other parts](x1c-validation.md). Each has a Studio
listing with a recorded digest. Models that trip one of our geometry warnings count like
any other.

**Configuration.** All 107 listings carry the same 618 Studio settings:
X1 Carbon, 0.4 mm nozzle, 0.20 mm Standard, Bambu PLA Basic, textured PEI,
two Classic walls, inner wall first, 15% zig-zag sparse infill at 0°,
aligned seams, arc fitting, automatic brim and no support. An algorithm is
in scope if this configuration reaches it, or one of the settings below.

**Settings.** The ports follow every process and material that Studio has for the
X1 Carbon, with each of its nozzles, and other values of their settings, from presets or
from our options: the place of seams, vertical shells, bridges, infill, walls down to
none, the resolution of slices, curves as lines, and a print by layer or by object.
Plates can have [several parts](#several-parts).

**Vendors.** Our built-in processes and those of all other vendors have the same
ports. What a process leaves open has Studio's default. Only the widths of the first
layer and of single kinds of lines go by `line_width` then. Three of the defaults have no
port: `wall_generator` is Arachne, `sparse_infill_pattern` cubic and `skirt_loops` 1.

Every process of another vendor that comes with Studio needs something without a port.
Most leave `wall_generator` open, and the others ask for `monotonic` as their
`internal_solid_infill_pattern`. We print Classic walls, no skirt, and zig-zag lines in
place of a pattern without a port. The diagnostics name each of these settings. So the
listings of these processes are not Studio's, unless such settings are changed.

The comparisons on this page are all for the X1 Carbon. Other printers use the ports as
well, but their G-code is our own generic listing.

**Not in scope** are Arachne perimeters, supports, scarf seams and several
materials. Arachne is in scope where Studio uses it to fill narrow solids. The
ledger lists all settings [without a port](studio-ledger.md#not-ported), and the
[few things](studio-ledger.md#ours-alone) that Studio does not have. There are no other
algorithms: if Studio's setting has no port, the slice goes on without it.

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
   machine policy and G-code stay separate. **Slices** shows the
   result: the stage has a card with counts, a drawing if there is something
   to draw, and the difference from the previous preview. `StageView` in
   `crates/slicer/src/native/shown.rs` hands them over, and a test in the app
   fails for a stage of an X1 Carbon print without a card or a reason. A
   setting without a number is a `Switch` in `crates/slicer/src/settings.rs`.
   The stage declares it like a number and names it in its text.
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
- An option that Studio does not have, if it changes paths.

A faithful port can make a number worse while a neighbouring step still
differs. Keep the port, record the change and port the neighbour.

## Safety checks

The checks for islands, cantilevers, long lines over air, the limits of the bed
and replay stay in place and still block export. They report on
the geometry and do not reshape it: no stage of ours trims or moves a Studio result to
satisfy a check.

The replay checks do not take the planner's word. They derive from the settings
how fast each wall may print over air, compare the volume of each path with its
replayed length, and ask of each long way without a retraction what Studio's rule
asks. A preview or an export fails if a wall over air was not checked.

If objects are printed one after another, **Validation** refuses what Studio refuses, by
Studio's own rule, and nothing else for the head and the rods. The export has files for a
single part only.

Two checks block nothing, because Studio prints the same, and the app shows what they find
as notes. The one for bridge landings looks for lines of bridges that end beyond their
support. The app and the command line say how many moves have such an end. The other one
looks for a nozzle that goes through a finished object, as on some ways without a lift.

Studio does not make these checks, and some of its paths fail them. With the
stock preset, 72 of the 107 fixtures pass the X1C export, 18 of
them with a warning of bridges, the Benchy among them. Each of the 72 files has
the executable block of Studio, byte for byte. The other 35 are blocked: 14
have a wall of more than 19 mm or a line of more than 14 mm over air, 10 a
cantilever of more than 3 mm, 8 a region too small for a path and 3 a part that
starts in the air.

`scripts/check-x1c-islands.py` measures the same from a listing alone. For the 107
fixtures it agrees with our checks. It cannot see the 8 parts that are blocked for an
island without a line, and it counts an arc of a bridge as one move where our check counts
its lines. Each of the three limits has tests with parts just below and just above it.

The files also have the lines that the printer needs around the layers: the
spaghetti detector, the power loss recovery, the scan of the first layer and the
exhaust fan. The checks demand them. The writer and the checks take these lines from the
same stage, though, so only a comparison with Studio finds a wrong one.

## State

**All 107 fixtures are equal, byte for byte.** `crates/clipper6` has Studio's
polygon kernel and `crates/studio` its slicing algorithms, both on Studio's
integer grid. `crates/slicer/src/native` runs them as stages. They make the paths of
every print, and nothing else does. The [port ledger](studio-ledger.md) lists each port
and what is left.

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
other ones have to give Studio's listings, too. We [compare](#check-it)
1,038 of them on six small parts, which makes 6,228 prints:

- every process and material that Studio has for the X1 Carbon, with each of its
  nozzles,
- 287 edits of our options, from the number of walls to the type of the
  plate. Those that an object can have for itself are also set for the object alone,
- 385 edits of Studio's presets, which then pass through the import.
  278 of them are Studio's half of the edits above.

**1,033 are equal, byte for byte.** The other five do not get as far: our
checks refuse to retract as fast as SUNLU Wood PLA wants to, with any of three nozzles,
and to travel on the first layer with an acceleration of 0, as our option and in a
preset.

Edits of these settings were compared on all 107 parts of the corpus, too, and are
equal:

| Settings | Edits |
|---|---:|
| Infill of another pattern, density or direction | 22 |
| Seams near the nozzle, at the back, at random and away from overhangs | 23 |
| No walls, walls that ignore overhangs, slices without closing or with every corner | 30 |
| Vertical shells and floating ones | 32 |
| Bridges of another angle, flow or thickness | 26 |
| Print by object, of a part alone on the plate | 15 |

Each edit counts once: one that changes the infill together with walls, shells or bridges
is in the row of these.

So were random combinations of settings, on small parts and on parts of the corpus:

| Combinations with | How many | Result |
|---|---:|---|
| any of the settings, on six parts and two plates each | 75 | 74 are equal. Our checks refuse the other one, again for SUNLU Wood PLA |
| any of the settings, on six parts | 320 | equal |
| a place for seams | 439 | equal |
| no walls, walls that ignore overhangs, or slices without closing or with every corner | 656 | equal |
| vertical shells or floating ones | 750 | 749 are equal. Studio refuses the other one |
| bridges, on every nozzle | 255 | equal |

Most of Studio's processes have a grid at 45° for sparse infill, and the
fixtures were made with lines along the axes. The import takes the infill of the
preset, so these lines are an edit of our options in the comparison with the
fixtures. **With the grid of the preset the 107 parts are equal, too.** The
comparisons of other presets have the infill of these, such as the gyroids at 45°
of the High Quality processes.

Two of our built-in processes are among the edits. Studio gets the settings that they
have, and its own defaults for the rest.

Processes of other vendors were compared on the X1 Carbon, too. Eleven vendors that come
with Studio have 182 of them. Studio refuses 19 for this printer, as their lines are too
thin. **The other 163 are equal, byte for byte**, on the six small parts. For that, each
[setting without a port](#scope) got a value that we print, and five processes an
acceleration of 500 mm/s² in place of 0, which our X1C listing refuses.

Settings without a port are not part of this. The import
[names](studio-ledger.md#not-ported) those that change what Studio prints, and
the numbers that it has to round. The X1C export then refuses the print.
`unread.txt` has the settings that the import passes over, with the reason why
Studio prints the same.

### Several parts

On a plate with more parts, printed by layer, Studio finds a new order for the
objects of each layer. It also labels them, so that the printer can leave out one
that failed. We do the same, and **Check labels** makes sure that every path, and
the way to it, is inside the label of its object.

**160 of 160 random plates are equal, byte for byte.** Each has two to five small
parts at random places: 60 plates have parts of the corpus, and 100 have others,
too. 340 random combinations of settings on 60 plates are equal as well.

Printed by object, all layers of a part come before those of the next one. Each part
has its own order, travel, speeds and G-code. **The 24 plates of
`plates-by-object.txt` are equal, byte for byte, with 28 settings each.** They have two
to four parts. In half of them the parts are far from each other, and in the other half
as near and as high as Studio allows. 180 random combinations of settings on random
plates, which are 1,440 prints, are equal as well, and so are 342 on 60 other plates. A
part alone on the plate only gets another place.

Studio does not slice a plate if the head or the rods could hit a finished object, or if
one stands on an excluded area. The comparison fails if our check says something else, in
either direction. **In 1,344 prints of random plates, with 12 sets of values for the head,
the rods and the lid, Studio and we refuse the same 551**, and the other listings are
equal. So are the results for 52 plates right at the limits.

An object can have settings of its own. About 350 random edits of one of two objects,
on 12 plates printed by layer and by object, are equal, too.

The places are given, because Studio's arranger is
[ported for a single part only](studio-ledger.md#differences-that-remain).

### Check it

```sh
cargo run --release -p plate-archive --example studio_parity -- CORPUS
```

slices all 107 parts and compares the executable part of each listing with
Studio's, byte for byte: commands, comments and progress. It lists the cases
that differ and fails if there are any, or if the recorded listing of a public part
is another one than `references.txt` has. `--only NAME` picks cases
and `--write DIR` saves both sides for `diff`.

The recorded listings come from a Mac, whose C library has other sines than that of
Linux. So on Linux five of them differ from ours in the last digit of a few commands:
`development-gear`, `held-out-spacer`, `reserve-cap`, `seventh-gauge` and
`twelfth-tolerance`. Compare with the reference program on the same machine there, by
`CORPUS --settings STUDIO_DEFINED --only Stock,Corpus --parts all`.

The tool reads Studio's presets from the app in /Applications. If there is none, as on
Linux, `SLICER_BBL_MANIFEST` has to name them for every command on this page that runs
`studio_parity`. The [build for Linux](../crates/studio/oracle/README.md#on-linux) leaves
them next to the program: `SLICER_BBL_MANIFEST=STUDIO/profiles/BBL.json cargo run …`.

`CORPUS/cases/NAME` has `part.stl`, `app.gcode`, which the installed Bambu Studio wrote,
and `reference.gcode`. `scripts/studio-app-listings.py CORPUS` writes each missing
`app.gcode` with the installed app on a Mac. Then `corpus.py references CORPUS` and
`corpus.py app CORPUS` make the reference and compare the two. Most models are not ours to
publish, so the corpus is not part of the repository. Whoever has a copy can [check
it](x1c-validation.md#get-the-parts).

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
all of them. With `--spread` each setting gets one of the parts, and `--share 2/3`
takes the second third of the settings. `--only` picks
settings by a part of their name, and `--write DIR` saves both listings of each
print that differs.

Every print goes through the X1C export of the app, and a file that this gives
has to have Studio's executable block, too. These files in
`crates/plate-archive/examples/studio_parity` say what to print and what to expect:

| File | Content |
|---|---|
| `settings.txt` | the edits |
| `plates.txt` | 60 plates with two to five public parts of the corpus |
| `plates-by-object.txt` | 24 plates with two to four public parts of the corpus that Studio can print one after another |
| `corpus.gcode` | all settings that the listings of the corpus have |
| `refused.txt` | the settings that our checks refuse, and why |
| `exports.txt` | what the export says to each part with the presets as they come and with the settings of the corpus: that there is a file, with what warning, or why not, in the words of the app. The export has no file for any other setting |
| `unread.txt` | the settings of Studio that the import neither reads nor names, by the reason why Studio prints the same |
| `references.txt` | the SHA-256 of the executable block that the reference program writes on x86-64 Linux for each of the 53 public parts, with the presets as they come and with the settings of the corpus: 106 digests. The file says how to make it again |

Besides a difference, these make the sweep fail:

- Our checks or the export refuse something else, or let something of these
  through. If a change of the checks is meant to do that, change the files with it.
  `--write DIR` saves the new `exports.txt`.
- Studio refuses to slice something.
- We do not offer the same presets for the X1 Carbon as Studio.
- An option or a type of plate has no edit, or a setting that the import reads has
  the same value everywhere. Two lists in `settings.rs` name the exceptions: what
  Studio does not have, what has no port, what changes nothing with one material and
  without supports, what describes the machine, and the templates of the X1C, which
  all of these prints share.
- Studio has a setting that the import neither reads nor names, and `unread.txt` does
  not have it, or has one too many. The sweep imports presets with every setting of
  `corpus.gcode` to see that.
- The reference program has a setting that `corpus.gcode` does not have.
- On x86-64 Linux, the reference program writes something else for a public part than
  `references.txt` has. So our patches cannot take the reference away from Bambu Studio
  unnoticed. The run prints the new lines, and `--write DIR` saves the new file. Before
  using it, let `corpus.py` compare the new build with the recorded listings.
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
the X1 Carbon. With `--refused N` the run also fails if Studio refuses another number
of prints.

An edit can start from any process that comes with Studio, also from one of another
vendor, as in
`[; Qidi: 0.20mm Standard @Qidi XPlus3] internal_solid_infill_pattern=zig-zag, wall_loops=3`.
Studio then has its own defaults for what the process leaves open. A setting
[without a port](studio-ledger.md#not-ported) needs another value, like the pattern here.
The JSON file and the folder of that vendor have to be next to `BBL.json`. The build for
Linux has only those of Bambu Lab.

An edit can also start from one of our processes, as in
`[; Built-in: 0.20 mm Standard] ours | Studio's`. Studio does not know these. So the edit
needs both sides, and Studio's has to name every setting of the process that is not
Studio's default, as the last two lines of `settings.txt` do.

```sh
scripts/random-studio-plates.py CORPUS SEED COUNT [--by-object] > FILE
cargo run --release -p plate-archive --example studio_parity -- CORPUS --settings STUDIO_DEFINED --only Corpus --plates FILE --explore
```

compares [plates of two to five parts](#several-parts). A line of the file has
the names of the parts and where the origin of each goes, from the zero of the machine:
`joint@80.5,120 shelf@140,120.25`. With `--edits` each plate is also printed with
those settings. With `--by-object` the script leaves room for the head between the
parts, often only just enough. `--only Sequence=ByObject,print_sequence=by` then prints
them one after another.

`scripts/compare-studio-templates.py DIR` compares only the lines that the
printer's G-code templates give, in the listings that `--write DIR` saved. It
expects all 221,627 of them to be the same and leaves out the progress of the
time estimator.

`crates/slicer/tests/studio.rs` slices three small parts of our own, a plate with
several objects and one whose objects are printed one after another, and expects what
Studio wrote for them. For two of the parts and both plates, with short templates, that
is the whole executable block. One part also has the sparse infill of a grid and of
gyroids, and the walls start where Studio starts them with each place for seams. Random
seams are compared on Linux only.

The modules in `crates/slicer/tests/studio` check the rest without Studio. `edits.rs`
says for 41 numbers and 5 switches which stage of an object is the first that may run
again, that copies share their work and that a setting of one object stays there.
`whole.rs` checks by geometry that parts with 0, 1 or 2 walls and a density of 100, 15
or 0% have no gaps and no line twice, and that solid layers, bridges and islands are
where the settings want them. `clearance.rs` has plates right at the limits of Studio's
rule for the head and the rods.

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
| Options, in two shares | all presets and edits of the sweep, with our six small parts |
| Corpus, every part | the 53 public parts with the presets as they come and with the settings of the corpus, and Studio's listings of them with the digests of `references.txt` |
| Corpus, every option, in three shares | all presets and edits again, each with one of the public parts |
| Corpus, several parts | the 60 plates of `plates.txt` with the presets as they come and with the settings of the corpus |
| Corpus, several parts, one after another | the 24 plates of `plates-by-object.txt` with every edit for a print by object, as our options and in Studio's presets |
| Corpus, more parts, in two jobs | the [1,152 others](#other-parts) with the presets and with the settings of the corpus. Studio has to refuse 46, no more and no fewer |
| Graph of stages | the [promises of the graph](#check-the-graph) for five public parts, and the undo of an edit with the cache of the app for all 53 |
| Tests | the tests of the workspace but for the app, on Linux. Some have listings of Studio that were recorded on a Mac |
| Tests of the app | those of the app and its viewport, on a Mac |

Three more jobs make what these need: **Bambu Studio** builds the reference program,
**Comparison tool** builds `studio_parity`, and **Models of the corpus** gets the parts.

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
  Undoing the edit recomputes nothing. The edits are 27 numbers and 5 other settings,
  a box added to the mesh and a move of one of two parts. The other settings are
  vertical shells that are enabled, partial or disabled, and floating shells and
  narrow infill that are not detected.
- Undoing an edit of a speed also recomputes nothing with the cache of the app, 384 MiB.
  For each part the tool prints how much the slices before and after the edit need, and
  how much ran again. Three parts are too large: `development-gear`, `held-out-torture` and
  `reserve-cap`. `TOO_LARGE` in
  [`architecture.rs`](../crates/plate-archive/examples/studio_parity/architecture.rs) names
  them and says how much they need. The tool fails if the undo runs anything for another
  part, or if one of the three fits. If a part outgrows the cache, make `Stage::bytes()`
  smaller or the cache larger, and leave the list as it is.
- The move runs none of the stages that make the paths of a part.
- A stage only runs after an edit if something before it gave another output,
  or if it declares that it reads the setting.
- No stage gives the same output again because of a setting that its layer does
  not need.

With `--undo` the tool checks only the undo with the cache of the app. With
`--by-object` it prints the part and a small box one after the other. `--from START`
begins with another configuration than the standard one, such as "Random seams".
`STARTS` in `architecture.rs` has their names. `cargo test -p slicer --test studio` makes
the same checks for each setting that is no number. The tool prints a broken promise at
once, as `BROKEN`, and lists them again at the end.

A test also changes all settings one after the other, each also while its neighbours in the
list have other values. Each slice uses what all edits before it left in the cache, and has
to equal a cold one. That finds a key without something that only matters together with
another setting.

A setting that is no number may only be in the key of a stage if it can change the result.
The tests look for stages whose key changes with such a setting on the same input, and whose
output never does. Three are left, with the reason in `WITHOUT_EFFECT` in
`crates/slicer/tests/studio/architecture.rs`.

For the last point the tool looks at every run that was not reused and gave
the same output as before the edit. If a stage before it gave another output,
the run is legitimate: the graph compares contents, and here they changed. If
not, or if the input has the same fingerprint, only settings can have changed
the key. A stage for a whole object or plate may do that. The tool names these
stages for each edit. A run for one layer may do it only with the settings below, which
`crates/slicer/tests/studio/exceptions.rs` lists for the checks. In each case
the setting takes part in the work, and only the result tells that it made no
difference:

| Stage | Settings | What only the run finds out |
|---|---|---|
| Print order, Travel moves, Path speeds, Layer G-code | all that they read | whether a layer needs the setting: cooling, for example, has to add up the time of a layer to compare it with the shortest |
| Part fan | all that it reads | whether the layer before leaves another speed of the fan |
| Slice closing | closing radius, wall resolution | whether a layer has gaps to close, or nearly straight corners to remove |
| Footprint | first layer height, elephant foot | how much of the first layer is wide enough to shrink |
| External walls | thin walls, wall resolution | whether an island has thin parts, or points to remove |
| Islands without walls | wall resolution | whether an island has points to remove |
| Open tops | area threshold | whether the layer above leaves something open |
| Classic walls | number of walls, single walls on the first layer and on top, detection of overhangs, speed of gap fill and of overhangs, infill, wall resolution | whether another wall fits, and whether walls overhang or leave gaps |
| Inside walls | shortest gap fill, infill overlap, wall resolution | whether a short gap would get a line, and whether the area for infill has room for the overlap |
| Arc fitting | wall resolution | whether other points make other arcs |
| Surface types | top and bottom layers | whether the layer has such surfaces, once there are shells or none |
| Vertical shells | top and bottom layers, smallest sparse area, infill | whether another layer within reach covers less than the others, and whether a small area was solid anyway |
| External surfaces | number of walls | whether the surfaces meet below the walls |
| Shells above bottoms | bottom layers, infill | whether a surface that could go further ends at this layer, as below a top right above it |
| Shells below tops | top layers, infill | the same for the layers below a top |
| Bridge candidates | infill | whether solid infill needs a bridge over the infill below, which holds it at 100% |
| Infill below bridges | infill, infill direction, patterns of top, bottom and the layer below the top | whether the area below has room for lines that a bridge can hold on to, and whether another order of the areas changes them |
| Bridges over infill | bridge flow | whether threads of another thickness and distance get other anchors or another direction |
| Fill groups | patterns of top, bottom and the layer below the top | whether an area of that kind has the pattern in any case |
| Fills | infill direction | whether an area has room for lines |
| Seam candidates | place of seams, away from overhangs | whether an overhang is near a wall, and whether inner walls have other candidates |

Classic walls go through all steps for single walls on top even on a layer
that is covered everywhere. Clipper can give the same loop back with another
first point, and the seam depends on it. The walls do not read the area
threshold, but the areas that **Open tops** finds with it.

Edits of line widths are not part of this. A layer reads its widths before it
is known whether they make a difference.

The run over all 107 parts takes hours. The last one was on 28 December 2026, before the
older engine was removed, and all of it held. In the median an edit of a speed, an
acceleration, a retraction or the seam cost 3 to 13% of the work of a cold slice, and
one of infill, walls, shells or bridges up to 28%, each 0.1 to 0.4 s. Four top layers in
place of five cost nothing, as their thickness asks for five anyway. The move cost 12%
and the box in the mesh 68%. With today's stages the undo with the cache of the app was
checked for all 107 parts, and the rest for five of them. The tool gives the cache 3 GiB,
so that it holds two edits of the largest part. Only the undo with the cache of the app
has less.

With `--every-setting` the tool changes each number among the settings instead,
to another value and to zero. It starts from 20 configurations:

- the standard one,
- no infill, gyroids, and lines along the axes,
- no top layers, no walls, and walls that ignore overhangs,
- slices with every corner,
- no hops, and no default acceleration,
- seams near the nozzle, at the back, at random, and away from overhangs,
- partial and no vertical shells, none and no infill, floating shells not detected,
  and both partial and not detected,
- thick bridges of another flow and direction.

These are about 3,500 edits for each part, and hours for a large one. One small part,
`development-cube`, keeps the promises from all 20, printed by layer. Earlier revisions,
which still had another engine, kept them for 28 small parts from seven of these. A
layer height of 0 gives a tall part more layers than this cache can hold, so the tool
names that edit and leaves it out.

`crates/slicer/tests/studio/architecture.rs` makes these checks on small parts, by layer
and by object, without the fresh process.

## Done

The goal is reached when all of these hold.

1. Every port in the [ledger](studio-ledger.md) equals Studio, and each
   difference that remains there has been accepted. No step of ours without a
   counterpart in Studio alters a path.
2. The executable block of all 107 fixtures equals the reference, byte for
   byte.
3. The graph keeps its promises on all of them.

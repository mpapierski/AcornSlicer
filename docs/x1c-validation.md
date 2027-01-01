# The corpus

The 107 parts that we compare with Bambu Studio, 3DBenchy and 106 others: what they are
for, where they come from, and how to get and use them. What the comparison says today
is in [Bambu Studio parity](studio-parity.md#state), and so are the
[settings](studio-parity.md#scope) of all listings.

This page was a diary of our own older algorithms until the end of 2026: how near each
change brought them to Studio on a growing number of parts. They are gone, and so are
the tools that measured them. `git show b3603e9:docs/x1c-validation.md` still shows it.

## Protocol

1. **Freeze first.** The parts of a comparison are chosen and their digests written down
   before anybody looks at a result.
2. **Real parts and shapes at a limit.** Real parts show what people print. Shapes that
   we made ourselves put one rule of Studio to the test, such as a direction, a rounding
   or a width.
3. **No near duplicates.** Of a family of similar models the corpus has one, and no file
   twice.
4. **As they come.** Nobody scales, turns or repairs a model before it is sliced.
   Supports stay off, also where a part would need them.
5. **Nothing is left out.** A part that our own checks refuse stays in the corpus and
   counts like any other. Its listing has to be Studio's, too.
6. **No help with the comparison.** Nothing is moved, aligned or sorted before it.
7. **Find the first step that differs.** If a listing differs, look for the first stage
   that does, and compare it with the pinned source of Studio. The
   [oracle](../crates/studio/oracle/README.md) writes the state of Studio after each
   step. A total that gets closer proves nothing: two errors can cancel each other.
8. **New parts for a blind test.** Once somebody has looked at a part, it only guards
   against going back. Whether a port is right shows on parts that nobody has seen.
   Today a script [makes them](#new-parts) with a seed that was not used before.

## Groups

The parts came in 28 groups, in this order, and the first part of a name tells the
group. Until 2026-12-21 each group was frozen before it was compared for the first time,
and then joined the ones before. Somebody has looked at all of them by now, so no group
is a blind test any more. `docs/studio-corpus.sha256` has all names with their digests.

| Group | Parts | Remarks |
|---|---|---|
| `development` | bracket, cone, cube, gear, holder, posts, torus | To look for the first difference |
| `held-out` | clip, knob, rounded, spacer, teardrop, torture, washer | Kept aside until a change was ready. `torture` is a test print that has many features in one |
| `unseen` | adapter, latch, lock | |
| `new` | diamond, disc, mount, sensor | The lowest section of the diamond is only 0.20 mm wide |
| `fresh` | controller, countersink, display | |
| `reserve` | cap, coupling, cover, screw | |
| `third` | enclosure, magnet, stage | |
| `fourth` | junction, wheel, wing | |
| `fifth` | cable, pin, slot | |
| `sixth` | clamp, fitting, sample, tire | |
| `seventh` | bolt, gauge, tester, track | Mechanical parts. The digests of the files decided which |
| `eighth` | connector, fit, power, siren, tube | Kinds of parts that the corpus did not have yet |
| `ninth` | catch, fixture, housing, hub, splitter | Mechanical parts of other kinds again |
| `tenth` | baseplate, gasket, hook, rail, shim | |
| `eleventh` | axletool, clip, cover, frame, shell | In the file of the clip 36 edges do not fit together |
| `twelfth` | button, lightmount, oring, pulley, tolerance | |
| `thirteenth` | recessed-strip, sloped-body, taper, thin-rim, upright-panel | |
| `fourteenth` | cross-drilled, diagonal-port, inclined-strut, perforated, triple-arch | The strut ends in a point at 35 mm. Studio stops at 34.6 mm, where it is 0.5 mm wide |
| `fifteenth` to `twenty-fourth` | the [shapes](#our-own-shapes) below | Ours |

The first part of all is `benchy`. It was there before the groups.

## Our own shapes

The 26 parts of the last ten groups are ours, made with a program. They are in
`crates/plate-archive/examples/studio_parity/models`. Most groups were made for one
question. Where there is an angle, the shape is turned by it on the bed, so that its
edges do not follow the axes.

| Part | Size in mm | |
|---|---|---|
| **Widths and areas near a limit, at an angle** | | |
| `fifteenth-double-window`, 29° | 38.3 × 29.7 × 7.4 | Two windows with a roof at 5 mm |
| `fifteenth-offset-neck`, 38° | 29.9 × 27.7 × 6.0 | A narrow neck out of the middle |
| `fifteenth-stepped-rib`, −21° | 29.3 × 22.4 × 8.4 | Tops at three heights |
| `fifteenth-tilted-collar`, 17° | 23.3 × 23.1 × 7.0 | Seven sides that lean |
| **Solid bands and the direction of holes** | | |
| `sixteenth-cam-sleeve`, −13° | 21.8 × 18.8 × 5.8 | A tapered sleeve with its hole off the centre |
| `sixteenth-sinuous-rib`, 27° | 52.3 × 30.1 × 3.8 | A curved rib whose width changes |
| **Where a layer is cut** | | |
| `seventeenth-open-sector` | 35.7 × 36.0 × 3.8 | A part of a ring |
| `seventeenth-punched-link` | 26.7 × 19.9 × 2.6 | A link with holes |
| `seventeenth-stepped-bushing` | 24.0 × 24.0 × 5.2 | Steps at 1.3 and 3.3 mm, each in the middle of a layer |
| `seventeenth-twin-pier-shelf` | 26.0 × 10.0 × 7.8 | A shelf on two piers, with its underside at 4.5 mm, in the middle of a layer |
| **Roofs over sparse infill** | | |
| `eighteenth-offset-slots`, −18° | 46.1 × 37.1 × 5.6 | |
| `eighteenth-paired-risers` | 36.0 × 20.0 × 6.6 | |
| `eighteenth-skewed-terrace`, 16° | 40.7 × 31.1 × 8.6 | |
| **Sloped walls** | | |
| `nineteenth-bevelled-rim`, 7° | 49.1 × 19.9 × 6.4 | |
| `nineteenth-flared-bore`, −7.5° | 35.5 × 25.7 × 6.8 | An oval hole that gets wider |
| **The direction of bridges over sparse infill** | | |
| `twentieth-blind-pockets` | 37.5 × 34.7 × 8.2 | A top that rises by 5° |
| `twentieth-port-wedge` | 38.7 × 26.8 × 6.6 | A top that rises by 3°, with an opening through the part |
| `twentieth-tiered-weir` | 50.8 × 47.2 × 9.2 | The same in steps |
| **Seams on leaning and round walls** | | |
| `twenty-first-leaning-bezel` | 40.7 × 32.8 × 5.2 | Walls that lean by 4 to 5° |
| `twenty-first-lobed-seal` | 36.4 × 26.7 × 4.2 | |
| **Short ways between the lines of a top surface** | | |
| `twenty-second-dogleg-shelf` | 21.5 × 14.2 × 3.8 | |
| `twenty-second-notched-window` | 25.1 × 23.7 × 3.2 | With narrow gaps to fill between two lines |
| **Bridges that cross the sparse infill below** | | |
| `twenty-third-switchback-roof` | 39.3 × 36.1 × 8.4 | |
| `twenty-third-terraced-court` | 45.4 × 42.6 × 6.0 | |
| **Made with the ports, without a note why** | | |
| `twenty-fourth-stair-notch` | 30.4 × 25.4 × 6.4 | |
| `twenty-fourth-tapered-flexure` | 32.6 × 17.9 × 4.8 | |

## Parts of others

The Benchy and the other 80 parts were made by others. The repository has none of them.

27 are public. `crates/plate-archive/examples/studio_parity/models.txt` has for each of
them the file, its page, the licence and the author:

| From | Licence | Parts |
|---|---|---|
| [Bambu Studio](https://github.com/bambulab/BambuStudio), its models and calibration prints | AGPL-3.0 | `development-cone`, `development-cube`, `development-posts`, `development-torus`, `held-out-rounded`, `held-out-teardrop`, `held-out-torture`, `new-diamond`, `new-disc` |
| Printables | CC0-1.0 | `eleventh-clip` |
| Printables | CC-BY | `third-magnet` |
| Printables | CC-BY-SA | `fifth-cable`, `tenth-rail` |
| Printables | CC-BY-NC | `eleventh-frame`, `new-mount`, `reserve-screw`, `sixth-tire`, `unseen-lock` |
| Printables | CC-BY-NC-SA | `held-out-spacer`, `sixth-clamp`, `sixth-sample`, `tenth-baseplate`, `third-enclosure`, `thirteenth-taper`, `twelfth-pulley` |
| [Repository of 3DBenchy](https://github.com/CreativeTools/3DBenchy) | none in the list | `benchy` |
| Bambu Lab's wiki | none in the list | `tenth-shim` |

The other 54 are not ours to publish. The repository only has their names and digests.

Some licences do not allow publishing what is made of a model. That counts for G-code as
well, so do not put listings of these parts into the repository, into an issue or into
the log of a public run. `studio_parity --private` names a part that differs without
quoting its G-code.

## Get the parts

```sh
scripts/fetch-corpus.sh DIR
```

copies our 26 shapes to `DIR/cases/NAME/part.stl` and downloads the 27 public parts. It
only takes a file with the digest that the corpus has. If one is gone or has changed, it
names the page that it came from.

Whoever has the whole corpus can check it. This has to run in its directory:

```sh
shasum -a 256 -c REPOSITORY/docs/studio-corpus.sha256
```

For each of the 107 parts the list has three files: the model, and two listings of
Studio with the settings of the corpus. `app.gcode` comes from the installed app, and
`reference.gcode` from `studio-defined`, the [same program without its reads of freed
memory](../crates/studio/oracle/README.md).

## Make the listings

On a Mac with Bambu Studio 02.09.02.62 in /Applications, this writes an `app.gcode` for
each part that has none:

```sh
python3 scripts/studio-app-listings.py DIR
```

The script passes `--allow-rotations=0`. Without that Studio can turn a part on the bed
while it arranges it, even with `--orient 0`. All listings of the corpus were made so
that it cannot.

Then `crates/studio/oracle/corpus.py` writes what is missing of the references, or
compares those that are there, and after that compares them with the listings of the
app:

```sh
python3 crates/studio/oracle/corpus.py references DIR
python3 crates/studio/oracle/corpus.py app DIR
```

Both take the program that [the build](../crates/studio/oracle/README.md#build) leaves,
or another one with `--binary`. How to compare our own listings with them is in [Check
it](studio-parity.md#check-it).

## New parts

For a comparison with parts that nobody has seen, take another seed than before.
`fetch-corpus.sh` uses 1 for its [1,152 parts](studio-parity.md#other-parts).

```sh
python3 scripts/more-studio-parts.py CORPUS STUDIO SEED COUNT DIR
```

`STUDIO` is a checkout of Studio's source. `DIR/cases` then has the models in it, shapes
at the limits of a nozzle, and `COUNT` of these models and of the parts in `CORPUS`,
turned, tilted, upside down or stretched. They need no listings: `studio_parity` with
`--settings` and `--explore` asks the reference program for each.

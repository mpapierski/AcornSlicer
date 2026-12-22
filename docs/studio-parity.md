# Bambu Studio parity

## Goal

**Port the Bambu Studio 02.09.02.62 algorithms that our fixtures reach
onto our typed, per-layer DAG, so that our toolpaths match Studio's on
those fixtures.**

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

The checks for bridge landings, islands, cantilevers, wall deviation,
clearance and replay stay in place and still block export. They report on
the geometry. They should not reshape it. Where one of our stages trims,
moves or rejects a Studio result to satisfy a check, the ledger lists it as
a deviation with the reason **gate**.

Studio does not make these checks, and some of its paths fail them. Of the
107 fixtures, 45 pass the X1C export with **Studio** and 56 with **Shorter
travel**, which trims bridges to their landings. The difference is ten models
with ends of internal bridges beyond their support, the Benchy among them,
and `nineteenth-flared-bore` with a line of 30.5 mm over air.

## State

All ports are in. `crates/clipper6` has Studio's polygon kernel and
`crates/studio` its slicing algorithms, both on Studio's integer grid.
`crates/slicer/src/native` runs them as stages. They make the paths when
**Path order** is **Studio**, the default for imported Bambu processes, and
every object uses settings that the ports cover. The
[port ledger](studio-ledger.md) lists each port and what is left.

| 107 fixtures | At `9f57dd7` | Now |
|---|---:|---:|
| Compared | 103 | 107 |
| Deposited area that differs, of 2.35 m² | 13,061 mm² | 4.8 mm² |
| Median area mismatch | 0.199% | 0% |
| Median travel mismatch | 0.99% | 0% |
| Sum of differences in retraction pairs | 1,143 | 6 |

Of the remaining 4.8 mm², 4.3 mm² are on `reserve-cap`, where twelve
floating shells depend on [Studio's run](studio-ledger.md#differences-that-remain).

**Studio differs more from itself.** Two runs of Studio on the same 106
files disagree on 15,895 of 2.08 million motion lines. Ours disagree with
one run on 13,632 and with the other on 5,876. Of these, 11 or 12 per
fixture are the [start and end](studio-ledger.md#differences-that-remain)
of the print.

**Bounds.** 104 fixtures are within the bounds below. `development-posts`,
`fresh-display` and `seventeenth-open-sector` exceed the one for travel, by
up to 1.1%. In these, Studio printed two islands or a floating shell in
another order in the recorded run. Against the second run, all three are
within every bound.

### Check it

```sh
cargo run --release -p profiles --example studio_parity -- CORPUS
```

slices all 107 parts and compares the executable part of each listing with
Studio's, byte for byte: commands, comments and progress. It lists the cases
that differ and fails if there are any. `--only NAME` picks cases and
`--write DIR` saves both sides for `diff`.

`CORPUS/cases/NAME` has `part.stl`, `app.gcode`, which the installed Bambu
Studio wrote, and `reference.gcode`. The models are not ours to publish, so the
corpus is not part of the repository. In its directory
`shasum -a 256 -c docs/studio-corpus.sha256` verifies a copy.

**The reference** is written by `studio-defined`, a build of the pinned source
that repeats every listing byte for byte. Studio itself does not: it reads
memory that it has freed. For 90 of the 107 cases the reference is what the
installed app wrote. The [oracle](../crates/studio/oracle/README.md) has the
patches, the build and `corpus.py`, which checks both statements.

`scripts/compare-studio-templates.py DIR` compares only the lines that the
printer's G-code templates give, in the listings that `--write DIR` saved. It
expects all 221,627 of them to be the same and leaves out the progress of the
time estimator.

`crates/slicer/tests/studio.rs` slices a small part and expects every line
of Studio's listing, with its feed, from the first deposit to the last.

`crates/studio/examples/parity.rs` gives each algorithm the state that
Studio had and compares the results bit by bit. It reads the dumps that
`corpus.py dumps` writes.

```sh
cargo run --release -p studio --example estimate -- CORPUS
```

estimates the times of the 107 listings and compares the marks with Studio's.

### Check the graph

```sh
cargo run --release -p profiles --example studio_parity -- CORPUS --architecture
```

checks what the graph of stages promises, for all parts or those of `--only`.
It does not read Studio's listings. It fails if one of these does not hold:

- The listing and the key and output of every stage are the same with 1, 3
  and all threads, and in a fresh process.
- After an edit, reused and recomputed stages together equal a cold slice.
  Undoing the edit recomputes nothing. The edits are twelve settings, a box
  added to the mesh and a move of one of two parts.
- The move runs none of the stages that make the paths of a part.
- No stage gives the same output again because of settings that it does not
  read.

For the last point the tool looks at every run that was not reused and gave
the same output as before the edit. If a stage before it gave another output,
the run is legitimate: the graph compares contents, and here they changed. If
not, or if the input has the same fingerprint, only settings can have changed
the key. A stage for a whole object or plate may do that, if it declares that
it reads the setting. The table names these stages for each edit. A run for
one layer must never do it, except in **Print order**, **Travel moves**,
**Path speeds** and **Layer G-code**: only while they run do they find out
whether a layer needs the setting. Cooling, for example, has to add up the
time of a layer to compare it with the shortest.

Edits of line widths are not part of this. A layer reads its widths before it
is known whether they make a difference.

`crates/slicer/tests/studio/architecture.rs` makes the same checks on a small
part, without the fresh process and the mesh edit.

## Done

The goal is reached when all of these hold.

1. Every port in the [ledger](studio-ledger.md) equals Studio, and each
   difference that remains there has been accepted. No step of ours without
   a counterpart in Studio alters a path.
2. All 107 fixtures produce a comparison.
3. Each fixture is within the bounds below, or the ledger names the
   accepted deviation that explains it.

| Quantity, per fixture | Bound |
|---|---:|
| Physical layers and Z heights | identical |
| Deposited area that differs, whole model | 0.1% |
| Deposited area that differs, each feature | 0.5% |
| Extruding path and filament | 0.05% |
| Model travel | 0.5% |
| Retraction pairs | 0.5%, at least 1 |

The bounds say when a port is finished. They do not rank or select changes.
Studio's own output is not fully repeatable, so a fixture may meet them
against either of two Studio runs.

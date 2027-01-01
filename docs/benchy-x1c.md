# 3DBenchy and the X1 Carbon

What we printed on a real X1 Carbon, and what a file for this printer needs, with the
reason for each part.

The README says [how to make a file](../README.md#local-x1-carbon-g-code-export), and
[Bambu Studio parity](studio-parity.md) how the files are compared with Studio's. This
page was a diary of our own older algorithms until the end of 2026. They are gone, and
so are the tools that measured them. `git show b3603e9:docs/benchy-x1c.md` still shows
it.

## Prints on a real machine

| Print | Made with | Recorded | Result |
|---|---|---|---|
| Block of 20 × 20 × 5 mm | `421d178` | 2026-12-19 | All 25 layers and a good part. The progress stayed at 0%, and the job counted as failed |
| 3DBenchy | `ae7529b` | 2026-12-20 | All 240 layers, 100% and FINISH, no alerts |

There is no record of any other print. **Both were made with our earlier algorithms. No
print with Studio's algorithms is on record.** Everything else on this page was checked
without a printer.

Both files were for the presets that the export still asks for: X1 Carbon with the 0.4
mm nozzle, 0.20mm Standard, Bambu PLA Basic, Textured PEI Plate, 220 °C and 55 °C, and a
part as it comes, without supports. The infill was not the grid of the preset. It had
separate lines of 15% density that changed their direction with each layer. The lines of
the printer's time-lapse were not in the files.

The Benchy is the one of the [corpus](x1c-validation.md#parts-of-others), with 225,706
triangles, upright and not scaled. Its listing had 78,187 lines of the model with
3,621.92 mm of filament. The digest of the printed file is not on record. Without the
display commands that the next section is about, it is the file of 4,564,643 bytes with
the SHA-256 `ae2bda6c8e6981450c5c74d65266f91e626ee732bfb02a30a6175a5107edfb5c`.

### X1C progress reporting

The record of the block from 2026-12-19:

> The 20 × 20 × 5 mm block printed from `421d178` reached layer 25 of 25.
> The operator reported a good finished part. Progress stayed at 0% and the
> job was reported as failed after parking. The file contained layer
> notifications but lacked percentage and remaining-time commands. The
> cause of the final job status remains unconfirmed.

The record of the next file, and of the Benchy:

> The subsequent offline export adds 102 display updates for the block
> and 137 for 3DBenchy. The initial commands are `M73 P0 R3` and
> `M73 P0 R37` respectively. These estimates cover model time and exclude
> printer procedures. Both listings end with `M73 P100 R0` after shutdown.
> Removing only the new display commands reproduced both previous standalone
> files byte for byte. […] The X1C subsequently reported
> 100% and FINISH at layer 240 of 240 for the separate-stroke Benchy from
> `ae7529b`, with no alerts in the final telemetry.

What this taught us:

- The printer takes its progress only from `M73 P… R…`. The layer notifications,
  `M73 L…` and `M991 S0 P…`, move the count of layers and nothing else.
- With these commands a job ended as finished. Whether the failure before came from
  their absence is not known. There is no record of another print of the block.
- The record does not say how the Benchy looked. So we know nothing about its bridges,
  its roof or its size.

## Local G-code export

The export writes one standalone `.gcode` file. It starts with our own header and a
short list of settings, and then has the executable block. This block is equal to
Studio's, byte for byte, for every part of the corpus that [gets a
file](studio-parity.md#safety-checks), as long as **Time-lapse** is on. The sections
below say what the block needs on this printer and why, so that somebody who changes the
writer knows what must not get lost. The export checks most of it by itself.

**No check replaces a print.** None can tell whether a part sticks to the bed, how far a
bridge sags, or what the printer makes of a command that only its firmware knows.

### Progress and time

The first command of the block is `M73 P0 R…` with the minutes of the whole print, and
the last one is `M73 P100 R0`, after the printer has shut down. The marks between them
come from Studio's estimate of the finished listing. Each layer begins with `M73 L<n>`
and `M991 S0 P<n-1>`.

### Comments for the viewer

Studio's preview takes the layers, the colours and the width of the lines from comments:
`; CHANGE_LAYER`, `; Z_HEIGHT:`, `; LAYER_HEIGHT:`, `; FEATURE:` and `; LINE_WIDTH:`.
The header has `; total layer number:` and `; max_z_height:`. On 2026-12-19 Studio
02.09.02.62 on a Mac opened a file of ours and showed the hull, cabin, roof, chimney and
purge lines, from layer 1 at 0.20 mm to layer 240 at 48.00 mm.

The times that it shows for our files are wrong: 5h 17m for the model of that file and
22m 24s for the preparation. Studio's own file had 31m 13s and 7m 15s. With another
second line, which names the program that wrote it, the same file of Studio had 5h 41m
and 22m 24s, although all its commands were the same. The
[viewer](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode/GCodeProcessor.cpp#L2742-L2769)
takes the limits of the printer only from files that name Studio. Ours name themselves,
so go by the time in the app and by the marks in the file.

### Motion limits

The block sets the limits of the machine first:

```gcode
M201 X20000 Y20000 Z500 E5000
M203 X500 Y500 Z20 E30
M204 P20000 R5000 T20000
M205 X9.00 Y9.00 Z3.00 E2.50
```

The preset has 9,000 mm/s² for travel, but the file has 20,000. For this kind of
firmware Studio [writes the limit of
printing](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode.cpp#L4176-L4185)
in both places. After that a single command, `M204 S…`, sets the acceleration of what
follows:

| What moves | mm/s² |
|---|---:|
| Lines of the first layer | 500 |
| Travel on the first layer, and the way to it | 6,000 |
| Outer walls | 5,000 |
| Travel of less than 1 mm to an outer wall | 250 |
| Top surface | 2,000 |
| Everything else | 10,000 |

### Carriage offset

The preset has `extruder_offset` at `0x2`. The coordinates in the file are those of the
carriage, so each Y of the model is 2 mm less than its place on the plate. The commands
for levelling and the outline in the plate archive do not move. Our first listing did
not have this and was 2 mm too far back. Studio with the offset set to 0 showed the
cause: in its file for the block 1,766 Y coordinates moved by 2 mm, and nothing else.

### Edges of the bed

With the offset and half the width of the line, each path has to stay between 0 and 256
mm. Two parts of the bed are not free:

- The front, up to Y 14 mm. The printer puts down filament there up to Y 12 mm while it
  measures the flow. The other 2 mm are our margin.
- The corner at the front left, 18 × 28 mm, where the cutter of the filament is.

### First layer

The preset asks for 0.15 mm of compensation for the elephant foot, and for lines 0.50 mm
wide. So the outer wall of the block runs 0.400 mm inside the edge of the model, and the
inner wall 0.857 mm. Without the compensation they would be at 0.250 and 0.707 mm.

### Deck of the Benchy

The Benchy has a wide flat deck at exactly 8.500 mm. That is the middle of layer 43,
where Studio cuts. A flat face on the cut belongs to the material right below it, so the
deck is the top of layer 43: a bridge on layer 39, three solid layers, and the top
surface. If all layers of the deck are one too low, look at this rule in
`crates/mesh/src/studio/sections.rs`. Studio itself moves the deck by a layer if the
model is 0.001 mm lower there.

### Cooling

The fan of the part is off on the first layer and then runs at full speed. The auxiliary
fan gets `M106 P2 S0` at the start and `M106 P2 S178`, which is 70%, from the second
layer. Our first listings did not have these two. If a layer takes less than 4 s, its
lines get slower, down to 20 mm/s. If that is not enough, the layer stays shorter than 4
s. Studio never waits, and neither do we.

### Procedures of the printer

Bambu Lab's own commands for the start and the end stand around the model. Many of them
only mean something to the firmware: for the Benchy 1,886 commands that our replay
cannot explain, 206 once and seven on each layer. We cannot check what they do. So the
export only takes the ones that we know from Studio 02.09.02.62:

| Commands | Count | What may differ |
|---|---:|---|
| Start of the machine | 514 | The area for levelling in number 182, `G29 A X… Y… I… J…` |
| Start of the filament | 2 | Nothing |
| Time-lapse | 6 on each layer | On every layer or on none |
| End | 63 | Three heights: 0.5 mm above the part, 100 mm above it but at most at 250 mm, and 2 mm below that |

The long ones are fixed by two digests in `crates/plate-archive/src/procedures.rs`. If
another version of Studio has other procedures, read what changed first. Then get the
new digests from a listing of Studio. The script stops if the number of commands is
another one, so change that in both places, too:

```sh
python3 scripts/check-x1c-plate.py STUDIO_LISTING
```

The area for levelling has to hold the whole model as seen from above, and not only its
first layer. For the Benchy that is 60.001 × 31.004 mm, starting at 97.9995, 112.498.
The first layer alone has 38.691 × 15.898 mm, and our first listing had that by mistake.

**Check X1C** also follows the conditions in the procedures: eight ways through the
start, for a print with or without levelling and calibration, and two through the end,
with or without a time-lapse. Each way through the start has to wait for the heaters and
end where the purge line does. Each way through the end has to lift the nozzle before it
parks, and switch off heaters and fans.

## Shells and layer support

Studio prints parts of a model that hang in the air, and we write its paths. So the
export looks at the result and refuses what would fail on any printer. **Validation**
names the first layer and the part.

| Refused | Example |
|---|---|
| A part of a layer that touches nothing below | A solid that floats from 2 to 4 mm beside a grounded one, 7 or 0.61 mm wide |
| A part of a layer without any line | A strip of 0.31 mm beside a block: too thin to print |
| A solid that no layer meets | One that is 0.06 mm high |
| A reach of more than 3 mm out from what holds it | A plate of 21 mm on a block of 8 mm. On two blocks, 5 mm apart, it passes |
| A wall of more than 19 mm over air, or another line of more than 14 mm | A plate over an opening of 20 mm. Over 10 mm it passes |
| A mesh with open edges or broken triangles | A block without one of its flat faces |

`crates/slicer/tests/islands.rs` has most of these. The limits are our own:

- **3 mm of reach** is a careful choice. Studio only warns, from [6
  mm](https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/PrintObject.cpp#L6789)
  on.
- **19 and 14 mm over air** lie just above the longest that the first listings of the
  Benchy had, 18.888 mm in a wall of the cabin and 13.017 mm in the roof. They say
  nothing about what the material can do.
- **Omitted details.** A region without a line may pass if the model is a single solid,
  the region has at most 1 mm², the layers above and below have lines, and all its
  corners lie within 0.050 mm of those of one of the two. Studio prints nothing in nine
  such places of the Benchy, the largest of 0.514 mm².

Ends of bridges without anything below [only give a
warning](studio-parity.md#safety-checks), as Studio has them in its own files.

The checks measure shapes. They do not see everything: a hull around the lines below can
reach over a hollow, and a group counts as held even if some of its lines are not. So a
wide ramp that moves out by 0.6 mm with each layer passes.
`scripts/check-x1c-islands.py` measures the same from the lines in a file, with nothing
of our code:

```sh
uv run scripts/check-x1c-islands.py LISTING
```

## Sliced plate inspection

`plate-archive` can also write a plate for inspection, `NAME.preview.gcode.3mf`. It has
the 17 parts that a plate sliced and saved by Studio has: the listing and its checksum,
five pictures, the settings, and what Studio wants to know about plate, filament and
layers. It has no mesh. **Do not print it.** Its title says so, and so does the first
line of its listing.

```sh
cargo run --locked -p plate-archive -- PART.stl NAME.preview.gcode.3mf
python3 scripts/check-x1c-plate.py STUDIO_LISTING NAME.preview.gcode.3mf
```

The script knows nothing of the code that wrote the plate. `STUDIO_LISTING` has to be
for the same part with the presets as they come, as a listing or as a plate. Studio
writes a plate to compare with like this, where `machine.json`, `process.json` and
`filament.json` are the presets with all that they inherit:

```sh
/Applications/BambuStudio.app/Contents/MacOS/BambuStudio \
  --load-settings "$PWD/machine.json;$PWD/process.json" \
  --load-filaments "$PWD/filament.json" --arrange 1 --orient 0 --allow-rotations=0 \
  --slice 0 --min-save --outputdir "$PWD" --export-3mf studio.gcode.3mf "$PWD/PART.stl"
```

Studio does not open such a plate of ours as a project. On 2026-12-19 it said that the
file has no geometry, which is true. It opened its own plate without a mesh. The
standalone `.gcode` opens.

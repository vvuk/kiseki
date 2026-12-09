# Exclude object: cancel one object of a running print (proposal)

Status: **ACCEPTED; slices 1 (the G-code layer), 2 (API, state
document, `kiseki-cli`; section 15) and 3 (web plate view; section 16) built on the simulator** (feature ksk-nqp5; slices in "Beans" at the
end; what slice 1 built, and where it departs from this design, is in
section 14, "As built"). The eight decisions of section 13 were made by the user on
2026-12-06, all as recommended, and are marked DECIDED where they apply.
Other choices in this design stay PROPOSED, and unresolved points OPEN.

## 1. What it is and is not

A job file whose slicer labelled its objects lets the user cancel one
object while the rest of the plate prints. From the moment the exclusion
takes effect, every motion line inside that object is dropped. The file's
own position (X/Y/Z, E, G92, modal state, firmware retraction) is still
tracked, so the moves after the dropped stretch land exactly where the
file meant them to land. The filament ends up retracted or not as the file
expects.

It is not:

- an edit of motion already planned, shaped or streamed. Moves already
  handed to the machine still run (section 5.4);
- an un-exclude. An excluded object stays excluded for the rest of the job
  (PROPOSED: re-including it would print on top of missing layers);
- a geometric filter. Nothing is clipped by outline. The slicer's start
  and end markers alone decide what belongs to an object, and the outline
  is only for display;
- a firmware, wire or `SCHEMA_HASH` change. It is host only:
  `kiseki-gcode`, `kiseki-config` (command lists), `kiseki-api`,
  `kiseki-printer`, `kiseki-cli`, `web/`.

## 2. Sources (clean-room)

Designed from the slicers' own documentation and release notes about their
output, from slicer output excerpts, and from first principles. No
firmware or front-end code or docs were read. All sources were read on
2026-12-06.

| # | source | what it says |
|---|---|---|
| S1 | PrusaSlicer 2.7.0-alpha1 release notes, <https://github.com/prusa3d/PrusaSlicer/releases/tag/version_2.7.0-alpha1>, section "Cancel object (Marlin, RRF and Klipper)" | `Print Settings -> Output options -> Label objects` takes `Disabled`, `OctoPrint comments` and `Firmware-specific`. Firmware-specific emits `M486` for Marlin/RRF and `EXCLUDE_OBJECT` for the Klipper flavour, and nothing for any other flavour. "List of all objects is emitted at the very beginning of the print." Outline polygons come with the Klipper flavour |
| S2 | PrusaSlicer 2.7.3-alpha1 release notes, <https://github.com/prusa3d/PrusaSlicer/releases/tag/version_2.7.3-alpha1> | the start and end marks were misplaced, so a deretraction was missing after travels to objects following a cancelled one. In sequential printing, the uncompensated retractions of a cancelled object summed up and could unload filament past the drive gears |
| S3 | PrusaSlicer 2.7.2-alpha2 release notes (`.../tag/version_2.7.2-alpha2`) | special characters are filtered out of `EXCLUDE_OBJECT` labels |
| S4 | PrusaSlicer 2.9.0-beta1 release notes (`.../tag/version_2.9.0-beta1`) | object names in cancel-object G-code are trimmed, because very long names caused trouble |
| S5 | PrusaSlicer 2.6.0-beta1 release notes (`.../tag/version_2.6.0-beta1`) | label-object indexing fixed: each object gets an incremental index, plus comments |
| S6 | OrcaSlicer wiki, "G-Code Output", <https://www.orcaslicer.com/wiki/print_settings/others/others_settings_g_code_output.html> | `gcode_label_objects`: comments that label moves with their object (index or name). `exclude_object`: "define each object and mark where it starts and ends ... `EXCLUDE_OBJECT_DEFINE`, `EXCLUDE_OBJECT_START` and `EXCLUDE_OBJECT_END` for Klipper, and `M486` for Marlin and RepRapFirmware". The outline is simplified (Douglas-Peucker, `exclude_object_tolerance`, default 0.1 mm, 0 keeps every point of the convex hull). Labels may be left out with single-extruder multi-material or wipe-into-object/infill |
| S7 | OrcaSlicer v2.5.0-beta and v2.5.0-alpha release notes (`github.com/OrcaSlicer/OrcaSlicer/releases`) | detailed outlines make very large arrays on crowded plates. `; printing object` comments number each object and copy |
| S8 | OrcaSlicer v1.6.0 release notes | object labels broke on model names with spaces: **names with spaces occur** |
| S9 | SuperSlicer release notes 2.5.59.2 (Klipper-flavour `EXCLUDE_OBJECT`), 2.3.55.5 and 2.3.56.2 (`M486`), <https://github.com/supermerill/SuperSlicer/releases> | the same two families |
| S10 | CuraEngine issue #1369, <https://github.com/Ultimaker/CuraEngine/issues/1369> (from a search excerpt), and an UltiMaker community forum thread | Cura writes `;MESH:<name>` before each object's moves and `;MESH:NONMESH` for travel at layer ends and for support. There is no end marker and no list up front, and the placement of the travel around the comment is disputed |
| S11 | a PrusaSlicer pull request diff (#13641; slicer code, AGPL, not firmware), seen only as a search-result excerpt | literal forms `EXCLUDE_OBJECT_DEFINE NAME='<name>' CENTER=<x>,<y> POLYGON=<polygon>` and `EXCLUDE_OBJECT_END NAME='<name>'` (single quotes), and `M486 S-1` |
| S12 | a user post of PrusaSlicer-family output on the Bambu Lab forum ("Label Objects") | comment form `; printing object <name> id:<n> copy <m>` |

The marker **names** are pinned by S1, S6 and S9. Their **parameter
syntax** (quote style, `CENTER` and `POLYGON` format, characters allowed
in names) comes only from S11, a code excerpt rather than documentation.
It is **OPEN** until the user supplies sample files (section 12, O1).
`M486` parameter syntax is not documented by any slicer source read, so
it is not built now (decision 2, DECIDED: refused until a sample file
is supplied; draft bean ksk-zcxx).

## 3. Accepted markers (PROPOSED)

### 3.1 The `EXCLUDE_OBJECT_*` family

Today all three markers are on the harmless list (`kiseki-gcode`
`HARMLESS`, `kiseki-config` `HARMLESS_EXTENDED`; user decision
2026-11-27): they are skipped with a note. They become built-in commands:

| line | parameters | effect |
|---|---|---|
| `EXCLUDE_OBJECT_DEFINE` | `NAME=` (required), `CENTER=<x>,<y>` (optional), `POLYGON=[[x,y],[x,y],...]` (optional) | adds the object to the job's table (a second DEFINE of the same name updates centre and outline) |
| `EXCLUDE_OBJECT_START` | `NAME=` (required) | the named object becomes current (added to the table if not defined). A START while another object is current implicitly ends that one |
| `EXCLUDE_OBJECT_END` | `NAME=` (optional) | no object is current. A name that differs from the current object gets one note, and the current object still ends |

How the parameters are read:

- `NAME`: a bare word, a `"..."` value (today's lexer), or a `'...'` value
  (S11). One pair of matching outer single quotes is stripped. A
  single-quoted name containing whitespace needs a lexer change (O1).
  Names are compared exactly (case-sensitive) after quotes are stripped.
- `CENTER`: two finite numbers separated by a comma, in mm (logical
  frame, as the file's coordinates).
- `POLYGON`: a bracketed list of `[x,y]` pairs of finite numbers, at
  least three points. The polygon closes implicitly.
- Unknown keys are ignored, with one note per key name.

**Label metadata never stops a print** (DECIDED, user 2026-12-06,
decision 7). A marker
that cannot be read (missing `NAME`, a bad `CENTER` or `POLYGON`) is
skipped with a note, and the print goes on as if it were not there. A bad
outline drops only the outline, and the object stays in the table.

Limits (PROPOSED): names of at most 128 bytes (a label line with a longer
name is malformed: skipped with a note; added in the slice 2 fix round,
section 15), at most 1024 objects per job, at most 512 points per
outline and 65 536 outline points per job. Past a limit the object is
still printed but gets no outline (the point limits), or is not entered
and cannot be excluded (the object limit), with one note each. (As
built, one note per limit for the whole job, and at most 20 label notes
per job: section 14, departure 9.)

Outside a job (the console, `gcode.batch`, `exec`) there is no table: the
three markers are accepted and do nothing, with one note.

Interaction with macros: today a config macro may take a harmless name
(`docs/user/08-supported-gcode.md`, "Macros"). Once the three become
built-ins, a macro with one of these names is a config load error, as
for any built-in name. This behaviour change was accepted by the user on
2026-12-06 (nothing is released, so no alias). Existing tests that use them as harmless words
(`kiseki-gcode` `lib.rs` `parses_the_subset`, `tests/macros.rs` around
lines 1031 to 1115, `kiseki-config` `tests/macros.rs` 603 and 786) move
to other harmless names.

### 3.2 Other label styles

| style | source | status |
|---|---|---|
| `M486` (Marlin/RRF flavour) | S1, S6, S9 | stays an unknown command: the job stops at the first one, as today. Its parameters are not documented by any slicer source read. DECIDED (decision 2): implemented later from a sample file, draft bean ksk-zcxx |
| `; printing object ...` comments | S5, S7, S12 | not read (DECIDED, decision 1). There is no documented end form (O2) and no list up front |
| Cura `;MESH:` comments | S10 | not read (DECIDED, decision 1): no end marker, no list up front, support is one `NONMESH` pseudo-object, and the travel placement is disputed |

### 3.3 Files without labels

Everything is as today. The job's object table is empty, and an exclude
request is refused with `this job's file labels no objects (slicer:
enable "Label objects: Firmware-specific" with the Klipper flavour, or
"Exclude objects")`.

## 4. State model (PROPOSED)

### 4.1 Where it lives

```
JobHandle ─ Arc<ObjectCell> ─┐        (API thread: read the table, add to the excluded set)
                             ├─ Mutex<ObjectTable> { objects, current, excluded, generation }
Interpreter (job's) ─────────┘        (command thread: DEFINE/START/END, reads the excluded set)
```

- `ObjectTable`: objects in file order (name, centre, outline), the
  current object's index, the excluded set, and a generation counter
  bumped on every change. The interpreter caches the generation, so a
  motion line normally takes no lock.
- The interpreter holds `Option<ObjectCell>` (a job's: `Some`; console:
  `None`). It runs every line, including the lines a macro yields, so
  exclusion covers moves that come from macros inside an object.

### 4.2 Lifetime

| event | table and excluded set |
|---|---|
| job start | new, empty table |
| pause, resume | kept. An exclusion while paused applies at the next motion line after resume |
| done, cancelled, failed | the live table ends with the job. Its names and excluded set go into `last_job` (section 7) |
| daemon restart | not persisted. An interrupted print is reported, never resumed (user, 2026-11-30) |

### 4.3 Requests

| request | result |
|---|---|
| exclude a known, not-yet-excluded object | added to the excluded set; takes effect as in section 5.4 |
| exclude an already excluded object | succeeds, no change (idempotent, so a retried request is harmless) |
| unknown name | refused, with the known names listed (first 20) |
| no job, or the job is final | refused (`no job`) |
| the job is cancelling | refused |
| the last object that is not excluded | refused: `\`<name>\` is the last object still printing: cancel the job instead` (DECIDED, decision 4). As built: the last object not excluded among those the file has named so far (DEFINE or START); the job does not read ahead, so a finished object counts as still printing (section 14, departure 10) |
| un-exclude | not offered |

The same rules apply to the API, `kiseki-cli`, the web page and the
G-code form, whether it comes from the console (allow-list) or from a file
line. Console G-code goes between job lines. The API method is
immediate: it is answered on the intake thread, like `job.pause`, never
queued behind a console line.

The G-code form (DECIDED, user 2026-12-06, decision 8) is `EXCLUDE_OBJECT NAME=<name>`.
With no parameters it prints the table, one line per object
(`<name> [excluded] [current]`). It joins the console allow-list during a
print and the list in the allow-list refusal message.

## 5. The dropped stretch (PROPOSED)

### 5.1 When a line is dropped

The interpreter is **dropping** while the current object is in the
excluded set. This is checked at every motion line, so an exclusion of
the current object takes effect at the next motion line the runner reads
(mid-object). It applies to these commands:

| command | while dropping |
|---|---|
| `G0`/`G1` | not queued. File position `V` and the G-code E are updated, and E is classified (5.2) |
| `G2`/`G3` | not queued and not planned into chords. `V` takes the end point (X/Y/Z words, absolute or relative to `V`; missing words keep `V`, so a full circle ends where it began). Its E is classified as a move with X/Y motion. Geometry checks are skipped; parse errors still stop the job |
| `G4` | dropped (time inside the object) |
| `G10`/`G11` | not queued. Only the file's retraction state (`file_retracted`) is updated |
| `G90`, `G91`, `M82`, `M83`, `G92` | applied to the file's modal state. `G92 X/Y/Z` redefines the frame against `V` (`offset[i] += V[i] - v`), `G92 E` sets the G-code E |
| `F` on any dropped move | kept (modal) |
| `M104`/`M109`/`M140`/`M190`, `SET_HEATER_TEMPERATURE`, `TEMPERATURE_WAIT`, `M106`/`M107`, `SET_FAN`, `SET_LED`, `M220`/`M221`, `SET_PRESSURE_ADVANCE`, `SET_VELOCITY_LIMIT`, `SET_INPUT_SHAPER`, `M400`, `SET_GCODE_OFFSET` | executed as usual. They set plate-wide state that later objects depend on (slicers put fan changes inside object blocks). A wait still waits |
| `G28`, `FORCE_MOVE`, `Z_TILT_ADJUST`, `BED_MESH_CALIBRATE`/`G29`, `BED_MESH_CLEAR`, `M18`/`M84`, `M17` | the stretch is left first with a rejoin (5.3, separate-travel form), then the command runs (a slicer does not put these inside an object, but if one does, the machine is consistent before it). As built, `M18`/`M84` and `G28` of every axis leave without the travel (section 14, departure 8) |
| markers, `EXCLUDE_OBJECT` | as in section 3 |

`M114` while dropping reports the file's position `V` (what the file
believes). The status `z` stays the toolhead's real Z.

### 5.2 What is tracked

| quantity | while dropping |
|---|---|
| `R` | the real logical position: the queued machine pose minus the G92 offset, the applied G-code offset and the hop (`Interpreter::logical`). Unchanged |
| `V` | the file's logical X/Y/Z. Starts at `R` when the stretch starts and follows every dropped move |
| G-code E | updated in both E modes (absolute: `v - e`; relative: `v`), so the next real move's E delta is right |
| `B` | **retraction balance**, mm of filament, starts at 0. It adds the G-code E delta of every dropped move **except** a positive delta on a move with X/Y/Z motion (that is deposited plastic). So it holds retracts, unretracts, wipes that retract while moving, and E-only primes. As built, the change of the file's retraction depth over the stretch instead (section 14, departure 7) |
| `file_retracted` | the file's `G10`/`G11` state. `retracted` and `hop` (real) are unchanged |
| feed `F` | modal, as in the file. Also `F_travel`: the F of the last dropped move without E |

Why `B` (first principles, and S2): slicers bracket an object with a
retract on one side and an unretract on the other, and do not always
place the brackets inside the markers (S2 is a slicer bug of exactly this
kind). Dropping every E would leave the filament as retracted as it was at
the start of the stretch, while the file's next lines assume the
retraction state at its end. A missing deretraction then under-extrudes
the next object. Repeated in sequential printing, the extra retractions
add up and can pull filament out of the drive gears. Replaying only the
non-depositing E keeps the real filament position equal to what the file
expects, whatever the slicer's bracket placement. DECIDED (user,
2026-12-06, decision 5).

The flow factor (M221) does not apply to `B` (it is an E-only move, as
today's rule: flow scales only extruding X/Y/Z moves). The cold-extrusion
guard applies to the rejoin moves as to any other.

### 5.3 Rejoin: leaving the stretch

The stretch ends at the first motion line read while not dropping (after
`EXCLUDE_OBJECT_END`, or at the `START` of an object that is not
excluded), or before a command from the "left first" row above. The
interpreter then queues, in this order:

1. **Retract side.** If `B < 0`: an E-only move of `B` at the F of the
   last dropped E-only move (else `F`). If `file_retracted` and not
   `retracted`: `G10` as usual (hop included).
2. **Z up.** If the Z the next move starts from is above `R.z`: a Z-only
   move up to it (`F_travel`, capped by the axis limits).
3. **Travel.**
   - The next line is a travel (no E, or a negative E only): it is
     **folded**. It is planned with `V` as the base for relative words
     and unnamed axes, so the toolhead goes straight from `R` to that
     line's target. The excluded object's area is never revisited.
   - The next line extrudes (positive E with X/Y/Z motion, including an
     arc), or the stretch is left before a "left first" command: first a
     separate travel to `V` (X/Y at `F_travel`), then the line as usual.
4. **Z down.** Only for the separate-travel form, when `V.z < R.z`: a Z
   move down to `V.z` after the X/Y travel.
5. **Unretract side.** If `B > 0`: an E-only push of `B`. If `retracted`
   and not `file_retracted`: `G11` as usual (hop lowered).

Then `B = 0`, `R = V`, `retracted = file_retracted`. Folding is DECIDED
(user, 2026-12-06, decision 6).

Z rule (PROPOSED): no X/Y travel of the rejoin runs below the higher of
the old and the new Z, so the nozzle cannot drag through parts printed at
a lower height while a layer change happened inside the stretch.

The G-code offset (`u`) and the hop enter as for any move. The rejoin
moves go through `Interpreter::linear`, so the target rule of
`docs/gcode-offset-proposal.md` (a move naming X/Y/Z carries the pending
change), bed-mesh compensation, axis-limit checks and the speed factor
apply unchanged.

A file that ends while dropping (no `END`, no motion after it): no rejoin.
The job ends as usual. `B` is not replayed (nothing follows to need it).
As built, a stretch still open at the end of the file is closed with the
retract side and the Z rise (section 14, departure 8).

### 5.4 Timing and the queue

| case | when it takes effect |
|---|---|
| object not yet started (or between its blocks) | at its next `EXCLUDE_OBJECT_START`: nothing of it is queued from then on |
| object currently printing (mid-object) | at the next motion line the runner reads. Everything already handed to the machine still runs: up to about `MAX_PLANNED_AHEAD` 2 s + 250 ms horizon + `PENDING_AHEAD` 250 ms + the move under way (the bound measured for pause, about 3 s worst on `test-print.gcode`, `docs/host-architecture.md` "Print jobs") |
| while paused | at the first motion line after resume |

Dropping is not a cancel of queued motion. Cutting the window
(`stop_motion`) and re-reading the file would be a "fast pause" (bean
ksk-bx56) and is out of scope. DECIDED (user, 2026-12-06, decision 3):
the latency is accepted.

**Lookahead.** Dropped lines queue nothing, so the planner sees the last
real move followed by the rejoin moves, which are ordinary moves: a corner
or, with an E-only retract between them, a stop. The window's invariant
(it always ends at rest) is untouched. Skipping a long stretch takes host
time with nothing queued. If it exceeds the planner's 20 ms quiet-input
gather (`docs/host-architecture.md`, "Runs"), the run ends at rest and
the rejoin starts a new run with a lead. That is one extra stop, never an
underrun. The parse cost per dropped line is unmeasured on the CM5. It is
zero in virtual time, so the simulator cannot show the extra stop
(known limitation, `docs/decisions.md` Architecture).

**Pressure advance.** No special case: advance is a transform of the
queued moves. The last printed move is followed by a travel or an E-only
move, as at every slicer travel, and the advance term decays across that
junction as at any stop or travel (`docs/host-architecture.md`, "Input
shaping and pressure advance"). Nothing is shaped or advanced twice,
because no planned move is rewritten.

## 6. Fault, stop, cancel, host loss, restart

| event | behaviour |
|---|---|
| machine fault during a job | the job fails as today. Table and excluded set go to `last_job` |
| cancel, estop, `machine.abort` | as today (the job ends). Exclusions end with the job |
| pause / resume | section 4.2. Pausing while dropping is fine: the toolhead rests at `R`. Resume reads on and rejoins at the first non-dropped motion line |
| `queue.clear`, reconnect, reload | refused or ended as today during a job; no extra state to carry |
| host loss | device side unchanged: no device holds object state. The device's host-loss timeout acts as today |
| daemon restart | the interrupted job is reported (journal) without its exclusions (PROPOSED: not journalled; the report says which file was printing, which is what matters) |

Safety: no new path can energise a heater or a motor. A dropped heater
command does not exist (heater and fan commands always run, 5.1). Rejoin
moves pass every check a G-code move passes (travel limits, cold
extrusion, homed axes). No slice is safety-critical in the `AGENTS.md`
sense. Slice 1 changes what motion is queued, so it gets the strongest
model for building and review.

## 7. API, CLI, web (built: sections 14 to 16)

Wire types in `kiseki-api` only. No `kiseki-proto`, `SCHEMA_HASH` or
firmware change: object state never leaves the host.

| surface | form |
|---|---|
| `job.objects` (read, intake thread) | `{ objects: [{ name, center: [x,y]?, polygon: [[x,y],...], excluded, current }], bed: { x: [min,max], y: [min,max] } }`. `bed` comes from the config's X/Y axis limits, for drawing. Empty `objects` for an unlabelled file; refused without a job |
| `job.exclude_object { name }` (immediate) | `Ack`, or a state error with the rules of 4.3 |
| state document, `job` | adds `current_object: Option<String>`, `excluded_objects: Vec<String>`, `object_count: u32`. No outlines in the state document: outlines can be large (S7), and the state is pushed on every change, so clients fetch `job.objects` when `object_count` changes |
| `last_job.status` | the same three fields at the end |
| event log | `object excluded: <name> (by <client>)`, and one when it takes effect (`dropping <name> from line N`) |
| job output, summary | one line at the end: `excluded objects: a, b` |
| `kiseki-cli objects` | the table (name, current, excluded, centre) |
| `kiseki-cli exclude NAME` | `job.exclude_object`. The name is exact, or a unique case-insensitive prefix resolved on the client from `job.objects` (an ambiguous prefix is refused, listing the matches) |
| web `#/control`, an "Objects" panel of its own (full width, between the Job and Files panels; section 16) | a plate view: SVG in bed coordinates (the bed rectangle from `bed`, each outline, or a dot at the centre without one). Current object highlighted, excluded ones hatched. Click selects, a confirm step names the object, then one `job.exclude_object` request (never re-sent). A plain list next to it works without outlines. The view is hidden when `object_count` is 0 |

## 8. Tests (simulator, virtual time)

Fixtures are synthetic labelled files written from the forms in section 3
(three or four objects with outlines). A real PrusaSlicer and OrcaSlicer
sample is added once the user supplies one (O1).

| test | checks |
|---|---|
| `excluded_object_extrudes_nothing` | exclude B before its first START: no extruder motion between B's markers in any layer (motor E steps recorded per line span); A and C are bit-identical to a run without B's blocks except at the rejoin |
| `positions_exact_after_stretch_absolute_e` / `_relative_e` | after each dropped stretch, M114 and the queued machine pose equal a reference run's at the same file line (G90/M82 and G90/M83 files; G91 file) |
| `retraction_balance` | retract inside, outside and across the markers (S2's layout among them): real E after the rejoin equals the file's expectation; no double retract after N sequential-style objects |
| `firmware_retraction_in_stretch` | `G10`/`G11` (with z-hop) inside and across a stretch: hop and retract state reconciled at the rejoin |
| `mid_object_exclusion` | exclude the current object from another thread at a known virtual time: the rest of it after the queued bound is dropped; nothing queued before the request is altered (segments bit-identical up to that point) |
| `pause_exclude_resume` | pause inside A, exclude A while paused, resume: no A motion after resume, rejoin to the next object, positions exact |
| `arcs_in_excluded_object` | G2/G3 (I/J, R, full circle, helix) inside B, absolute and relative: no chords queued, `V` = arc end, positions exact afterwards |
| `rejoin_shape` | a travel after END is folded (one move from `R` to its target, the excluded area not crossed); an extruding line after END gets a separate travel; Z rises before X/Y when a layer change happened inside |
| `heater_and_fan_inside_stretch_run` | M106/M104/SET_FAN inside B take effect while B is excluded |
| `markers_never_stop_a_print` | malformed DEFINE/START/END, unknown keys, over-limit outlines: notes only, the job finishes |
| `request_rules` | unknown name, last object, idempotent repeat, no job, after the job ended |
| `g92_and_offset_in_stretch` | G92 X/E and `SET_GCODE_OFFSET Z_ADJUST` inside a stretch: target rule and frame exact after the rejoin |
| API / CLI / web | `job.objects` and `job.exclude_object` round trip, state fields, immediate during a dwell, event lines; `kiseki-cli exclude` prefix rules; web fixture, plate view render, one request per confirmed click |

## 9. Costs

| item | figure |
|---|---|
| device flash, RAM, wire | none |
| host RAM | per job: about 100 B per object + 16 B per outline point; at the limits about 1 MiB, typical plates (10 objects, 50 points) about 10 KiB |
| host CPU | one generation compare per motion line; dropped lines cost their parse only (unmeasured on the CM5) |
| API wire | `job.objects` once per job (or when the count changes): typical about 10 KiB JSON, at most a few MiB at the limits; the state document grows by three small fields |

## 10. Build plan

| slice | content | crates | size | safety |
|---|---|---|---|---|
| 1 | markers as built-ins (lists in `kiseki-config`, harmless list shrinks), `ObjectCell` on `JobHandle`, dropping and the rejoin in `Interpreter`, arcs and G10/G11 in a stretch, `EXCLUDE_OBJECT` G-code form and allow-list, summary line, every simulator test of section 8 except API/CLI/web, user guide (`06`, `07`, `config.md` harmless list) | `kiseki-gcode`, `kiseki-config` | ~700 lines + ~600 test lines | motion-relevant: strongest model, independent review |
| 2 | `job.objects`, `job.exclude_object`, state and `last_job` fields, events, `kiseki-cli objects` / `exclude`, user guide (daemon and CLI pages) | `kiseki-api`, `kiseki-printer`, `kiseki-cli` | ~350 lines + tests | no |
| 3 | web plate view and list on `#/control`, API fixture, tests | `web/` | ~300 lines + tests | no |

Each slice lands on its own branch. Slice 2 is blocked by 1, and 3 by 2.
No hwtest beans: nothing here depends on hardware beyond what a G-code
move already does. A real print with an exclusion on the Ender 3 is
worth doing once slice 2 lands, and would get an hwtest bean then (O3).

## 11. Disagreements with older text

- `docs/config.md` ("Unknown G-code commands"),
  `docs/user/08-supported-gcode.md` (harmless list) and `kiseki-gcode`
  `HARMLESS` list `EXCLUDE_OBJECT_DEFINE`/`_START`/`_END` as harmless and
  skipped, and say a macro may take those names. This proposal makes them
  built-ins (3.1). Resolved with slice 1: those texts and the list now
  say that the labels are built-in commands.

## 12. OPEN

- **O1** Exact parameter syntax of the `EXCLUDE_OBJECT_*` markers.
  **Settled for OrcaSlicer** (2026-12-06, from real output: by layer, by
  object, with arc fitting; the file headers name OrcaSlicer 2.3.1;
  reduced copies are `configs/printers/orca-exclude-object*.gcode`):
  `EXCLUDE_OBJECT_DEFINE NAME=left_cube.stl_id_0_copy_0 CENTER=116,116
  POLYGON=[[111,111],[121,111],[121,121],[111,121],[111,111]]`. The name
  is unquoted, with the model's spaces already turned into `_` by the
  slicer and an `_id_<n>_copy_<m>` suffix; `CENTER` is unquoted `x,y`;
  `POLYGON` is closed by repeating its first point; numbers are plain
  decimals (`81.4995`). Every DEFINE comes before the start code and
  any START; `EXCLUDE_OBJECT_START NAME=` and `EXCLUDE_OBJECT_END NAME=`
  bracket each object's section, and by layer the objects alternate
  within a layer. Placement seen: the retraction and wipe that leave an
  object sit inside its markers, before END; the deretraction (`G1 E4`)
  is inside, after START (by object, between two blocks of the same
  object, it is outside); the layer change (`;LAYER_CHANGE`, `G92 E0`,
  the next retraction) falls inside the block of the last object of a
  layer. **Still open for PrusaSlicer**: no sample yet. The parser
  takes `'...'` and `"..."` around a value and whitespace inside
  `CENTER` and `POLYGON`; anything else that does not read is skipped
  with a note (decision 7). Needed from the user: one PrusaSlicer file
  (Label objects: Firmware-specific, flavour Klipper), ideally with an
  object name containing a space.
- **O2** Closed by decision 1: comment-style labels are not read, so
  their undocumented end marker is not needed.
- **O3** An hwtest for a real print with an exclusion (after slice 2).
- **O4** Whether the separate rejoin travel should use the config's
  travel speed instead of the file's last travel F (`F_travel`); PROPOSED
  `F_travel` because it is what the slicer chose for this printer.

## 13. Decisions

All eight DECIDED by the user on 2026-12-06, each as recommended. The
user also accepted the macro-name behaviour change of section 3.1.

| # | question | decided | why |
|---|---|---|---|
| 1 | which label styles are read | only the `EXCLUDE_OBJECT_*` family; no `; printing object` comments, no Cura `;MESH:` | the only style with a list up front, an end marker and outlines, named by the slicer docs (S1, S6) |
| 2 | `M486` files | stay refused (unknown command, the job stops); implement later from a user-supplied sample (draft bean ksk-zcxx) | no slicer source documents its parameters |
| 3 | mid-object latency | accepted: up to about 3 s of the current object already queued still prints; no queue cut | cosmetic; a queue cut needs the fast-pause work (ksk-bx56) |
| 4 | excluding the last object still printing | refused: "cancel the job instead" | explicit; the user keeps the choice |
| 5 | filament across a dropped stretch | replay the non-depositing E (balance `B`) as one E move at the rejoin | keeps the filament where the file expects whatever the bracket placement (S2) |
| 6 | rejoin shape | fold into the next travel, Z up first; a separate travel only before an extruding line or a "left first" command | never drives back over the failed object |
| 7 | malformed markers | skipped with a note; the print goes on | label metadata cannot affect motion |
| 8 | G-code form of the request | `EXCLUDE_OBJECT NAME=<name>` (no parameters: list), on the console allow-list and allowed in files and macros | natural member of the marker family; usable from macros and the console |

## 14. As built (slice 1, ksk-zdij, 2026-12-06)

Built in `kiseki-gcode` (`src/objects.rs`, the gate in
`Interpreter::execute`, the job runner) and `kiseki-config` (the command
lists). Simulator only; nothing here depends on hardware beyond what a
G-code move already does, so there is no hwtest bean (O3 stays for a real
print after slice 2). User-facing description:
`docs/user/08-supported-gcode.md`, "Object labels and excluding an
object".

**Structure.**

- `objects::parse` reads the three markers and `EXCLUDE_OBJECT` into an
  `ObjectCommand` (a built-in extended command, so `parse_call` handles
  file, console and macro lines alike). A marker never fails: what does
  not read becomes `ObjectCommand::Malformed` or a note on the command
  (also a lexer error such as an unterminated quote, caught in
  `parse_line`). The request is strict: a key other than `NAME` or a
  bare word is a parse error.
- `ObjectTable` (objects in file order, excluded flags, current index,
  outline point count) in an `ObjectCell` (`Arc<Mutex<..>>`). `Job`
  creates one per job; `JobHandle::objects()` and
  `JobHandle::exclude_object(name)` read and change it from any thread
  (refused before the job runs, after it ends and while cancelling); the
  job's interpreter holds a clone in `Interpreter::objects`. No
  generation counter: the gate takes the uncontended lock once per
  motion command, which is cheap enough (the proposal's cache is an
  optimisation not needed now).
- `Interpreter::object_gate` runs before every command (`execute`, and
  the job runner's arc path). With no table, or no excluded current
  object and no open stretch, it returns at once. Otherwise it drops,
  tracks or rejoins as in section 5; the open stretch is
  `Interpreter::stretch` (`V`, the retraction depth when it opened,
  `file_retracted`, the last travel and E-only feeds); the depth itself
  is `Interpreter::retraction_depth`, kept on every G0-G3 with E of the
  job. The rejoin goes through `Interpreter::linear`,
  `retract` and `unretract`, so limits, the hop, the G-code offset's
  target rule, the mesh and the speed factor apply as to any move; the
  balance `B` is one E-only `queue_move` that leaves the G-code E alone
  and takes no flow factor.
- Job end: the output gets `excluded objects: a, b`; `JobReport.objects`
  holds the table's final view (for `last_job` in slice 2); the
  interpreter handed back has no table and no stretch, so the daemon's
  console interpreter never carries one.
- The console allow-list during a job takes `EXCLUDE_OBJECT` (with and
  without `NAME`); the markers are refused there.

**Departures from sections 3 to 5, and why.**

1. *Lines after END join the stretch.* Section 5.3 ends the stretch at
   the first motion line read while not dropping. As built, a G0/G1 read
   after the object ended that moves neither X nor Y and lays down no
   plastic (a Z-only move, an E-only retraction or deretraction, a bare
   `F`), and `G10`/`G11`, still join the open stretch: its Z goes into
   `V`, its E into the retraction depth (departure 7), its retraction
   into `file_retracted`. The stretch
   ends at the first line that moves X or Y (or an arc, or a "left first"
   command). Why: OrcaSlicer starts every object with `G1 Z.6` before its
   travel. Folding that Z-only line, as written, would have sent the
   toolhead to the excluded object's last X/Y (the line's unnamed axes
   come from `V`), which decision 6 means to avoid; and a deretraction
   between two blocks of the same object (by object) belongs to the
   balance, not to the travel. With this rule the travel goes straight
   from where the toolhead waits to the next X/Y target, and the replayed
   balance keeps the filament exact (tested).
2. *Folded travel and the Z rule.* When the folded line's Z is below the
   real Z, its X/Y move runs at the real Z and a Z move down follows (the
   Z rule of 5.3 applied to the folded form too). The separate travel
   moves X/Y only, at the higher Z.
3. *G92 with nothing dropped yet* (the excluded object is current, no
   motion line read since): it runs as usual (the file and the toolhead
   agree); the stretch's G92 rule applies once a stretch is open.
4. *Separate travel F.* `F_travel` falls back to the modal F when the
   stretch had no travel move (O4 unchanged otherwise). The balance runs
   at the F of the last E-only move of the stretch, else the modal F,
   for both signs.
5. *A refused `EXCLUDE_OBJECT` in a file or macro* stops the job, as any
   refused line does (section 4.3 says the same rules apply to every
   form; this is what "refused" means for a file line).
6. *Macro bodies.* The markers are built-in extended commands, so a
   macro body using them is checked when the config loads: every
   parameter there must be one `KEY=VALUE` word (a `POLYGON` with spaces
   is a load error in a body; in a file it is read).
7. *The balance is a change of retraction depth* (review finding 2). As
   designed, `B` summed every non-depositing E delta of the stretch. With
   a slicer's "extra length on restart" each deretraction inside the
   object pushes a little more than its retraction pulled, and the sum
   came out as one large push at the rejoin (40 travels with 0.1 mm extra
   gave a 4 mm blob on the next object). As built, the interpreter keeps
   the file's retraction depth `D >= 0` through the whole job, on every
   G0-G3 with E, dropped or not: a negative E delta (E-only, or a wipe)
   adds `|d|`; a positive one, with or without X/Y motion, gives
   `D = max(0, D - d)`, and what it pushes beyond `D` is plastic. A
   stretch records `D` when it opens (`D0`); the rejoin replays
   `B = D0 - D` with `D` as of the line before the one that ends the
   stretch (the folded line's own E runs with it). So the replay is never
   more than one retraction. Decision 5's intent holds: the filament
   ends retracted or not as the file expects. What changes: the
   extra-on-restart pushes inside the skipped stretch, and a push with
   nothing retracted before it (a file's first prime), count as plastic
   and are skipped with it. For the S2 bracket layouts with equal
   retraction and deretraction lengths both rules give the same `B`
   (tested). `D` starts at 0 for each job (the job cannot know how the
   last job left the filament).
8. *Leaving where the print ends* (review findings 1 and 3). Three ways
   to leave a stretch:
   - *Travel* (section 5.3): at a line that moves X or Y, an arc, partial
     `G28`, `FORCE_MOVE`, `Z_TILT_ADJUST`, the mesh commands and `M17`.
   - *Park*, before `G28` of every axis: retract side, Z up to the higher
     of `R.z` and `V.z`, unretract side; no X/Y travel and no Z down
     (homing moves the toolhead itself).
   - *End*, at the end of the job's file (after or inside an excluded
     object) and before `M18`/`M84`: retract side (`B < 0` and the
     file's `G10`), Z up to the higher of `R.z` and `V.z`; no travel, no
     Z down, no push. Why: with departure 1, end code after the last
     object's END (a Z-only lift, an E-only retraction) joins the open
     stretch; with no X/Y line after it, it would never have run, and the
     nozzle stayed at print height on the plate. And `M84` straight after
     the last END used to drive the toolhead over the cancelled object
     and lower it to print height before releasing the motors.
   `Interpreter::end_stretch` is the End form; the job runner calls it
   after the last line.
9. *Label notes and names* (review findings 4, 5, 7). `EXCLUDE_OBJECT`
   refuses a second `NAME` and a single quote that does not close; a
   marker keeps the first `NAME` (a note) and is skipped when its `NAME`
   opens a single quote and does not close it (a note). A single-quoted
   name with spaces is joined from the lexer's words with one space each
   (the lexer keeps no whitespace), with a note. The limit notes carry no
   name (one per limit), and a job gives at most 20 distinct label notes,
   then one saying the rest are not shown, with no lookups after (a file
   with many bad markers cannot flood the output or slow the job).
10. *The last-object rule* (review finding 6), exactly: the refusal
   counts the objects not excluded among those the file has named so far.
   Without reading ahead the job cannot tell a finished object from one
   with layers to come, so a finished object counts (in a print by
   object the last unfinished object can be excluded, and the job then
   reads the rest printing nothing), and in a file that only names
   objects at their START the rule is stricter early on. A look-ahead
   would be slice 2 material at the earliest.

11. *Config: `exclude-object { retraction-correction #false }`*
   (user request 2026-12-06, ksk-iro8). Default `#true`, today's
   behaviour. With `#false` the E-only replay of `B = D0 - D` is not
   queued, in either direction, at any form of leaving a stretch (travel,
   park, arc, end, `M84`) for what the lines *inside the excluded
   object's markers* did. The stretch stays open past `EXCLUDE_OBJECT_END`
   for the absorbed Z-only / E-only / bare-F lines (departure 1); their
   retraction changes are outside the object and still replay.
   `Stretch::kept` sums the depth change made outside the markers
   (recorded by `track_outside` where the object ends and where an excluded
   object begins again, and at the exit), and `rejoin` replays
   `b = kept` instead of `D0 - D` (the object ends before the exit; if the
   exit comes while still inside the object, nothing of that part
   replays). Unchanged:
   the G-code E position in both E modes and `G92`, X/Y/Z, the Z rise,
   the folded or separate travel and Z down, and the `G10`/`G11`
   reconciliation (`file_retracted` against `retracted`). The split:
   the E-only replay is a correction of the filament (the retraction
   depth the file has reached), the `G10`/`G11` state is modal state of
   the interpreter like a position, and keeping it right is what lets a
   later `G11` in the file do what the file means. Cost of `#false`: a
   missing deretraction under-extrudes the next object's start, a missing
   retraction oozes on the travel, and a mismatch every layer can creep
   the filament. The interpreter reads the flag from the machine's config
   (no hand-over from the daemon). Tests: `off_*` in
   `crates/kiseki-gcode/tests/integration/exclude_object.rs` (retract inside and
   deretract outside in both E modes, the reverse, the end of the file,
   `M84`, `G10` inside with `G11` outside and back, a balanced stretch
   identical to the default, a retraction/prime after END, a mid-object
   exclusion to the end of the file, back-to-back excluded objects with a
   retraction between, the full `G28` and arc exits) and `exclude_object_node` in
   `crates/kiseki-config/tests/config.rs`.

Not built in slice 1: the event-log lines, the state-document fields,
`job.objects`, `job.exclude_object`, `last_job` fields, `kiseki-cli`,
the web view (slices 2 and 3; slice 2 is section 15).

**Tests** (`crates/kiseki-gcode/tests/integration/exclude_object.rs`, simulator,
virtual time). Each file runs plain and with an exclusion in identical
worlds; after every line outside an open stretch the queued X/Y/Z, the
G-code E and the retraction state are equal, and the machine E differs by
exactly the plastic the skipped lines would have deposited; after the
moves both runs share, no committed move extrudes inside the excluded
outline and every X/Y move across it runs above the height last printed.
Files: the three OrcaSlicer files (middle, first and left objects; arcs;
by object), synthetic files with absolute E, relative E, relative X/Y/Z,
firmware retraction with a hop, and the retraction brackets on either
side of the markers. Also: mid-object exclusion between lines;
pause, exclude while paused, resume (job); exclusion from the job handle
and the console during a job; the rejoin's shape (Z rise, fold, separate
travel, `M114` inside a stretch); a stretch that ends retracted with the
file unretracted (`G11` at the rejoin); fan and `G92` inside a stretch;
`G92 X/Y` and `SET_GCODE_OFFSET Z_ADJUST` inside a stretch; the request
rules; malformed markers; a file without labels (identical committed
moves with and without a table); moves from a macro inside an excluded
object; `G28 Z` inside a stretch (the travel to the file's position
first) and a file that ends while dropping; the last object excluded with
a Z-only end and an E-only or `G10` retraction after its END (the
comparison also checks the end of the file, after the runner's
end-of-file step, so an open stretch at the end cannot hide a lost park);
the same as a job; "extra length on restart" inside an excluded object
(no accumulated push) and a shortfall (no growing retraction); `M84`
straight after the last END; `G28` inside a stretch (no travel); the
arcs file as a job, whose committed moves equal the line-by-line
compared run (the job runner's own arc path). The synthetic files
retract once after the opening travel, as a slicer does after its purge
line. Unit tests in `objects.rs` cover the parser forms (also a second
`NAME`, an unclosed single quote, a joined name), the table limits and
the cap on label notes.

## 15. As built (slice 2, ksk-wt1c, 2026-12-06)

Built in `kiseki-api` (`lib.rs`, `text.rs`), `kiseki-printer` (`core.rs`,
`convert.rs`, `journal.rs`) and `kiseki-cli` (`client.rs`). Simulator
only. User-facing description: `docs/user/06-running-kiseki.md` "Excluding an object" and the `objects` / `exclude` rows of its command
table. No `kiseki-proto`, evaluator or firmware change, and slice 1's code
is untouched.

- **Wire.** `Call::JobObjects` (`job.objects`, class read) answers
  `JobObjectsResult { objects: [ObjectState { name, center, polygon,
  excluded, current }], bed: BedRange { x, y } }`; `Call::JobExcludeObject`
  (`job.exclude_object { name }`, class immediate) answers `Ack`. The
  methods list in `hello` grows by two. `JobStatus` gets `current_object:
  Option<String>`, `excluded_objects: Vec<String>` and `object_count: u32`
  (all `serde(default)`, so an older journal still reads). They are filled
  for the state document's `job`, the `job` topic and `last_job.status`
  (`convert::job_status_objects`, from `JobHandle::objects()` and
  `JobReport.objects`); every other `JobStatus` has them empty. The web
  fixture (`web/src/lib/api/fixture.json`) and `web/src/lib/api/types.ts`
  carry the new shapes; the plate view itself is slice 3.
- **Daemon.** `job.objects` and `job.exclude_object` are answered on the
  intake thread from the `JobHandle` in the live state; the exclusion is
  `JobHandle::exclude_object`, the same path as the G-code `EXCLUDE_OBJECT`,
  so the rules and messages are slice 1's, wrapped as a `state` error
  `job.exclude_object: <why>`. A request with no job is `no job`. A new
  exclusion refreshes the state document at once. `bed` is the config's X
  and Y axis limits, kept in `Shared` and renewed by `config.reload`.
- **Events.** `object excluded: <name> (by client N)` for a new exclusion
  (none for a repeat); ``exclude object `<name>` refused (by client N):
  <why>`` at warn level for each refusal (including "no job" and "no
  labels").
- **Journal.** `restore` clears the three fields of an interrupted job
  (exclusions are not journalled, section 6).
- **`kiseki-cli`.** `objects` prints one line per object (`name
  [excluded] [current] center X.. Y..`; `the job's file labels no objects`
  for an empty list). `exclude NAME` fetches `job.objects`, picks the
  exact name, else the one name it is a case-insensitive prefix of
  (`client::resolve_object`), and sends `job.exclude_object` with the full
  name; unknown and ambiguous prefixes are refused on the client (exit 1)
  listing the objects or the matches (at most 20). Both are in `COMMANDS`,
  so the console and the tui accept them as typed commands; `status` shows
  `excluded: a, b` in the job line and `[object X]` in the live job line.
  Not in the `IMMEDIATE` list (they take one read plus one request).

- **Fix round (review of slice 2).** `job.exclude_object` is refused
  `the job is cancelling` while the daemon's own cancelling flag is set
  (the runner's status shows a cancel up to one status interval late).
  The state document and the `job` topic read `JobHandle::object_summary`
  (`ObjectTable::summary`: count, current name, excluded names, one short
  lock, no outline copy; 1024 objects of 64 points: 777 us for `views()`
  against 1 us) instead of `objects()`; `job.objects` keeps the full read
  (`convert::job_status_summary`). Object names are bounded at 128 bytes
  (`objects::MAX_NAME_LEN`) where label lines are parsed, so excluded
  names in every push are bounded: the one change to slice 1's parser.
  `kiseki-cli exclude` joins the rest of the line with single spaces (the
  console splits on whitespace and has no quoting), strips one pair of
  single quotes, and picks exact, then the single case-insensitive exact
  match, then the unique case-insensitive prefix. Known limits, as beans:
  no "takes effect" event (ksk-4k3l; clients read `current_object` in
  `excluded_objects` as "being skipped now"); a name-only request can land
  in the next job of the same file between the cli's two calls (closed by
  the job identifier, below).

  **Job identifier (ksk-6b6k).** `JobStatus.id` (state `job`, the `job`
  topic, `last_job.status`) is `<instance>-<n>`: the daemon's random
  `instance` (hello) and a counter bumped at every `job.start` in the
  daemon's live state. It is therefore new for every job and never repeats
  across a daemon restart. `job.objects` returns it as `job`;
  `job.exclude_object` takes an optional `job` and, when it is not the
  running job's, refuses with "the job has changed since the object list
  was read" and excludes nothing; absent (or `null`), the running job is meant
  (G-code, console and old clients unchanged); an empty string is a value
  and is refused as a mismatch, a non-string is a parameter error. `kiseki-cli exclude` passes the one
  it read with the list. Old journals have no `id` (`None`).

**Departures from section 7.**

1. *The "takes effect" event* (`dropping <name> from line N`) is not an
   event. The job already writes `exclude-object: skipping <name> from
   here` into its output, which ends in `last_job.output`; the runner has
   no hook to the daemon's event log and slice 1's code stays as it is.
2. *`job.objects` after the job ends* is refused (`no job`), as section 7
   says. The names and the excluded set live on in `last_job.status`, not
   the outlines.
3. *Outlines in the `job` topic.* None, as in section 7.

**Tests.** `crates/kiseki-printer/tests/integration/exclude_object.rs` (daemon, virtual
time, OrcaSlicer test file): no job, no labels, after the job; the list,
rules, messages, state fields, events, `last_job` and the output line; a
request while paused, then a cancel; an API exclusion in the heating wait
leaves the same extruder and motor steps as the same exclusion written as
a G-code line after the DEFINEs, and both differ from the plain run (the
last one is on the slow list). `kiseki-cli` `tests_client.rs`:
`objects_and_exclude_select_by_prefix` against a running daemon and
`prefix_resolution`. `kiseki-api` `text.rs` and the web fixture test, and
the journal test, cover the new fields.


## 16. As built (slice 3, ksk-td3j, 2026-12-06)

The Objects panel of `#/control`. Web only (`web/src/lib/control/`:
`Objects.svelte`, `plate.ts`, state in `view.svelte.ts`; the panel is
placed in `web/src/routes/Control.svelte`). No daemon, wire or fixture
change. User-facing text: `docs/user/06-running-kiseki.md` "The web pages".
Verified by component tests in jsdom only; the page was not looked at in
a browser.

- **When it shows.** While the job status has `object_count` > 0 and
  `job.objects` has answered with at least one object. Not with no job, a
  job without labels, or after the job ends (the list is dropped when the
  state has no labelled job).
- **Fetching.** `ControlView` reads `job.objects` when the pair (job `id`,
  `object_count`) in the pushed state changes, and again after an
  exclusion attempt (answer or refusal) and on a new connection. There is
  no timer. A pick survives a growing `object_count` and is dropped when
  the job identifier changes. Late answers of superseded reads are
  ignored. Excluded and current flags are taken from the job status
  (`excluded_objects`, `current_object`), not from the list, so they move
  with every push.
- **Plate.** An SVG whose user units are millimetres of the bed: the bed
  rectangle from `bed`, each outline as a polygon, an object with a centre
  but no outline as a dot (radius 2 % of the larger side of the view),
  an object with neither only in the list (a note counts them). Y is
  flipped (`plate.ts` `toSvg`): bed (min X, min Y) is the bottom-left of
  the picture, X to the right, Y up. Current: green, thick outline.
  Excluded: grey outline with a hatch fill, not focusable, not selectable.
  Selected: amber outline. "Zoom to the objects" (off by default) fits the
  view to the objects with a margin, at the bed's aspect, for one small
  object on a large bed; with 100 objects the plain bed view is used and
  the dots stay readable.
- **List.** Every object by name, with `current` and `excluded` chips; a
  button per object, disabled when excluded. The same selection as the
  plate (click, or Enter/Space on a focused shape).
- **Confirm.** Selecting shows "Exclude NAME?" with an Exclude and a
  Cancel button. Exclude sends one `job.exclude_object { name, job }`,
  `job` from the `job.objects` reply the plate was drawn from; no resend.
  It is disabled while a request is in flight, while the job is
  `cancelling`, and when only one object is left. A refusal (last object,
  job changed, cancelling, unknown name) is shown as "Not excluded: state:
  <daemon message>" and the list is read again.
- **Skipping now.** While `current_object` is in `excluded_objects` the
  panel says "Skipping NAME now". This follows the job's read position, a
  little ahead of the nozzle (section 15).
- **Tests.** `plate.test.ts` (corner mapping, flip, zoom, shapes),
  `Objects.test.ts` (panel absent with no job or no labels, outline, dot
  and bare shapes, coordinates, current and excluded from the status, 100
  objects, select and confirm: one call with name and job, cancel sends
  nothing, excluded not selectable, last object blocked, refusal shown and
  list re-read, refresh on a new job identifier and on a count change).

**Rules of the fix round (review of slice 3).**

- **A pick is bound to its list.** The selection is the pair (name, job
  identifier of the `job.objects` reply it was picked from). The exclusion
  request sends that pair and nothing else. `ControlView.selected` is the
  name only while the pair's identifier is the displayed list's, so a pick
  of another list can never be confirmed. When the pushed status names
  another job identifier (or no job), the list, the plate, the pick, the
  confirm and the notices are cleared at once, before the new
  `job.objects` reply; until it arrives the panel is not shown. A reply
  whose job is not the status's job is dropped, and a pick is accepted
  only on a displayed list of the status's job. A pick made for a later job
  survives the answer of an older request.
- **Dropped picks.** A pick of an object that another client excluded (a
  pushed status lists it, and it is not this page's request in flight), or
  that is gone from a re-read list, is dropped with a short notice; the
  confirm closes.
- **Exclude is enabled** only for a job that is `running`, `pausing` or
  `paused`, with the link open, no request in flight and more than one
  live object. Every reason that holds is shown under the buttons. The
  button reads "Exclude" (the name is in the confirm text and the button's
  title), so a name of any length wraps.
- **Keyboard and focus.** Opening the confirm moves focus to Cancel (the
  safe default); Escape in the panel cancels; closing returns focus to
  the element that opened it, or to the panel when that element is gone,
  no longer selectable, or after an Exclude. A repeated key event (a held
  Enter or Space) does not pick.
- **Overlap.** Larger outlines are drawn first (bounding-box area), dots
  last, so the smallest shape under the pointer is on top and takes the
  click. Excluded shapes take no pointer events, so a live shape beneath
  one can be clicked. The list is the unambiguous route.
- **View.** The default view is the bed joined with the extent of every
  outline and centre, so an object outside the bed limits is visible (the
  bed rectangle is still drawn). A zero-size or missing bed is not drawn;
  the view then fits the objects (padded), or a 100 mm square with none.
- **Re-rendering.** The panel reads the status as primitives (job
  identifier, object count, state, current object, the excluded set as a
  string-keyed set). The plate geometry (point strings, centres, order)
  derives from the list and view box only. A push that changes none of
  them touches no DOM node (tested with a mutation observer); an exclusion
  rewrites only that object's class and hatch. jsdom, 1024 objects of 64
  points (the per-job limit), same machine load: per-push cost 93 to 181
  ms before, 9 to 39 ms after (the rest is parsing the state and the
  `ControlView` update); first render unchanged (500 to 770 ms in both).
  Browser frame cost was not measured.
- **Tests added.** Job-change gap (same object name in the next job, a
  pick in the gap, a confirm open across the change, a late reply), an
  older request answered after the next job began, excluded elsewhere,
  gone from the re-read list, focus and Escape, held keys, Exclude disabled
  for a `done` job and every reason shown, overlap order, long names,
  objects outside the bed, a zero-size bed, reconnect, a superseded read.

## Beans

Feature ksk-nqp5. Slices: ksk-zdij (1, G-code layer), ksk-wt1c (2, API,
daemon, `kiseki-cli`; blocked by ksk-zdij), ksk-td3j (3, web; blocked by
ksk-wt1c). `M486` follow-up: ksk-zcxx (draft).

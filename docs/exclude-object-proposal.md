# Exclude object: cancel one object of a running print (proposal)

Status: **ACCEPTED, not built** (feature ksk-nqp5; slices in "Beans" at
the end). The eight decisions of section 13 were made by the user on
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

Limits (PROPOSED): at most 1024 objects per job, at most 512 points per
outline and 65 536 outline points per job. Past a limit the object is
still printed but gets no outline (the point limits), or is not entered
and cannot be excluded (the object limit), with one note each.

Outside a job (the console, `gcode.batch`, `exec`) there is no table: the
three markers are accepted and do nothing, with one note.

Interaction with macros: today a config macro may take a harmless name
(`docs/user/07-supported-gcode.md`, "Macros"). Once the three become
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
| the last object that is not excluded | refused: `\`<name>\` is the last object still printing: cancel the job instead` (DECIDED, decision 4) |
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
| `G28`, `FORCE_MOVE`, `Z_TILT_ADJUST`, `BED_MESH_CALIBRATE`/`G29`, `BED_MESH_CLEAR`, `M18`/`M84`, `M17` | the stretch is left first with a rejoin (5.3, separate-travel form), then the command runs (a slicer does not put these inside an object, but if one does, the machine is consistent before it) |
| markers, `EXCLUDE_OBJECT` | as in section 3 |

`M114` while dropping reports the file's position `V` (what the file
believes). The status `z` stays the toolhead's real Z.

### 5.2 What is tracked

| quantity | while dropping |
|---|---|
| `R` | the real logical position: the queued machine pose minus the G92 offset, the applied G-code offset and the hop (`Interpreter::logical`). Unchanged |
| `V` | the file's logical X/Y/Z. Starts at `R` when the stretch starts and follows every dropped move |
| G-code E | updated in both E modes (absolute: `v - e`; relative: `v`), so the next real move's E delta is right |
| `B` | **retraction balance**, mm of filament, starts at 0. It adds the G-code E delta of every dropped move **except** a positive delta on a move with X/Y/Z motion (that is deposited plastic). So it holds retracts, unretracts, wipes that retract while moving, and E-only primes |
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

## 7. API, CLI, web (PROPOSED)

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
| web `#/control`, Job panel | an "Objects" plate view: SVG in bed coordinates (the bed rectangle from `bed`, each outline, or a dot at the centre without one). Current object highlighted, excluded ones hatched. Click selects, a confirm step names the object, then one `job.exclude_object` request (never re-sent). A plain list next to it works without outlines. The view is hidden when `object_count` is 0 |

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
  `docs/user/07-supported-gcode.md` (harmless list) and `kiseki-gcode`
  `HARMLESS` list `EXCLUDE_OBJECT_DEFINE`/`_START`/`_END` as harmless and
  skipped, and say a macro may take those names. This proposal makes them
  built-ins (3.1). The old text stays until slice 1 is built. A pointer is
  added in `docs/config.md`.

## 12. OPEN

- **O1** Exact parameter syntax of the `EXCLUDE_OBJECT_*` markers (quote
  style, names with spaces or quotes, the `CENTER` and `POLYGON` format).
  Needed from the user: one G-code file each from PrusaSlicer (Label
  objects: Firmware-specific, flavour Klipper) and OrcaSlicer (Exclude
  objects on, flavour Klipper), a plate of two or three objects with one
  object name containing a space. Ideally also a sequential ("by object")
  print and one with arcs on.
  Status 2026-12-06: the coordinator is obtaining the OrcaSlicer sample;
  the PrusaSlicer sample is still owed by the user.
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

## Beans

Feature ksk-nqp5. Slices: ksk-zdij (1, G-code layer), ksk-wt1c (2, API,
daemon, `kiseki-cli`; blocked by ksk-zdij), ksk-td3j (3, web; blocked by
ksk-wt1c). `M486` follow-up: ksk-zcxx (draft).

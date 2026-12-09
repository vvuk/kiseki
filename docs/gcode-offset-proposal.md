# Live G-code offset (babystepping): proposal

Status: ACCEPTED (user decisions 2026-12-03). Built on the simulator, slices 1 and 2 (ksk-d1rt; section 13); not run on hardware (hwtest 255).
Implementation bean and hwtest bean: see "Beans" at the end.

## 1. What it is and is not

A user offset `u = [x, y, z]` (mm), separate from the G92 offset, added to
every G-code move target from the next planned move on:

```
machine (frame the planner sees) = logical + g92_offset + u
motor Z = machine Z + mesh(machine X, machine Y) * fade(machine Z)
```

It is the "babystep" of a first layer: the user nudges Z (and, if wanted,
X/Y) while a print runs, through G-code, the API, `kiseki-cli` or the web
page.

It is not:

- a change to anything already planned, shaped or streamed (no segment
  rewrite, no step injection);
- a change of the probe reference, the homing position or the bed mesh;
- saved to the config (a later follow-up, draft bean below);
- an M290 alias (none, user decision).

## 2. Where it fits in today's code

| step | code | what happens now |
|---|---|---|
| logical -> machine target | `crates/kiseki-gcode/src/lib.rs` `Interpreter::execute`, `Command::Move` (about line 1296) | absolute: `target = v + self.offset[i]`; relative: `target = q[i] + v` with `q = m.queued_pose()` |
| G92 | same file, `Command::SetPosition` (about line 1525) | `offset[i] = q[i] - v` |
| G92 offset reset | same file: G28 (about 1332), force-move (about 1353, moved axes), Z tilt (about 1377, Z) | `offset[i] = 0` |
| M114 | same file, about 1194 | prints `q[i] - offset[i]` |
| mesh compensation | `crates/kiseki-machine/src/machine.rs` `Machine::queue_move` (1982) -> `queue_move_with` -> `crates/kiseki-machine/src/mesh.rs` `compensated_specs` (521) | the machine-frame move is split and Z is lifted by `mesh * fade` looked up at the machine-frame XY |
| console lines during a print | `crates/kiseki-gcode/src/job.rs` `console_line` (about 826-880), allow-list; `docs/daemon-proposal.md` section 16 | allowed commands run between job lines at the planning point |

So `u` belongs in front of `Machine::queue_move`, in the interpreter's
target computation: the machine layer and the mesh see the shifted target,
the mesh is looked up at the real nozzle XY, and fade (a function of
machine Z) never scales `u`. This matches `docs/host-architecture.md`
"Bed mesh": the mesh acts on the machine frame, below the G-code layer.

## 3. Structure and data flow

### 3.1 Where `u` lives

`u` must outlive a job's `Interpreter` (a job has its own) and every G92
reset, so it is held once per daemon session next to the machine (a
`GcodeOffset` cell owned by the daemon core, shared by the console
interpreter and the job's interpreter; read at each move). Each interpreter
keeps `u_applied`: the value its last planned move used.

### 3.2 Target rule

With `q` the queued machine-frame pose and `L = q - g92 - u_applied` the
current logical position:

| mode | new machine target |
|---|---|
| G90 | `v + g92 + u` |
| G91 | `L + v + g92 + u` = `q + v + (u - u_applied)` |
| axis not named in the move | unchanged (`q`); the change applies to that axis on its next named move |

After planning, `u_applied = u`. The logical position is unchanged by an
offset change; the machine position shifts by the change on the next move
that names the axis. Nothing already planned is rewritten.

Decided (user, 2026-12-03, option A): a change of any axis rides on the
next move that names any of X, Y or Z, on all three axes: an axis the move
does not name moves by `u - u_applied` (if homed). A move naming only E
carries none. So the row "axis not named in the move" above holds only for
a move that names no X/Y/Z axis at all.

### 3.3 Other places that use the frames

| place | change |
|---|---|
| G92 | `offset[i] = q[i] - u_applied[i] - v` (G92 does not touch `u`) |
| M114 | logical = `q - g92 - u_applied`; adds a line `gcode offset X.. Y.. Z..` when non-zero |
| G28, Z tilt, force-move | still reset G92 offsets; `u` kept; `u_applied` set to 0 for the homed or reset axes only (the machine frame is redefined there, the next move applies the full `u` on them; a partial `G28 X` leaves the other axes' `u_applied` alone) |
| homing, probing, Z tilt and bed-mesh probing moves | never use `u` (machine's own moves) |
| axis travel limits | checked by the machine on the machine-frame target, `u` included |
| job start / end | `u` kept |
| pause / resume | resume returns to the saved logical position: the resume move is planned with the current `u`, so changes made while paused apply |
| job summary | prints `gcode offset X.. Y.. Z..` when non-zero |

## 4. Commands and API

| surface | form | class |
|---|---|---|
| G-code set | `SET_GCODE_OFFSET [X=] [Y=] [Z=]` | immediate |
| G-code adjust | `SET_GCODE_OFFSET [X_ADJUST=] [Y_ADJUST=] [Z_ADJUST=]` | immediate |
| mixed set and adjust of one axis | refused | |
| `MOVE=1` | idle only: queues a move of just the change (machine-frame delta, current feed capped by the axis limits); refused during a print and while paused | queued |
| `GET_GCODE_OFFSET` | prints the offset | read |
| M114 | reports it (above) | read |
| API | `gcode_offset.set {x?,y?,z?}`, `gcode_offset.adjust {x?,y?,z?}` | immediate |
| state document | `gcode_offset: {x, y, z}` | |
| `kiseki-cli` | `kiseki-cli offset z+0.02`, `kiseki-cli offset z=0.1` (several axes per call) | |
| web `#/control` | Z buttons -0.05 / -0.01 / +0.01 / +0.05 and an X/Y entry; one request per click, never re-sent; current value from the state document | |

`SET_GCODE_OFFSET` and `GET_GCODE_OFFSET` join the slice-3b console
allow-list (`job.rs` `console_line`) and its refusal message. An immediate
API call changes the cell at once; it is never queued behind a running
console command or a job line.

## 5. Limits

| rule | value |
|---|---|
| per-command change, per axis (adjust value; for a set, `|new - old|`) | `gcode-offset { max-change 5.0 }` in the printer config, mm; default 0.5 mm when the node is absent (DECIDED 2026-12-03) |
| total offset bound | none (user decision) |
| axis travel | the machine-frame target is checked as for any move; a move that would leave travel is refused as today (in a print: the job faults with the axis named) |
| non-finite value | refused |

## 6. Timing

The change takes effect on the first move planned after the command: the
latency is the depth of what is already planned and streamed, about 100 ms
on the simulator's dense jobs up to a few hundred ms on long moves, inside
the user's ~1 s bar. A long single move (a 200 mm first-layer perimeter
line) delays it until that move ends; acceptable, stated in the user guide.

## 7. Fault, stop, host loss, restart

| event | `u` |
|---|---|
| estop, latch, `machine.recover` | kept (DECIDED 2026-12-03) |
| `machine.abort`, job cancel, job fault | kept |
| device fault, `session.reconnect`, `config.reload` | kept (DECIDED 2026-12-03, "keep it for now, may revisit"; carried by the daemon core into the new `Machine`) |
| daemon restart | reset to 0 (never persisted) |
| host loss | device side unchanged; nothing in the device knows `u` |

No wire change, no `SCHEMA_HASH` change, no firmware change.

## 8. Tests (simulator, virtual time)

| test | checks |
|---|---|
| `adjust_applies_to_next_move` | Z_ADJUST between two G1; the second move's machine Z differs by the change, the first's queued segments are bit-identical to a run without it |
| `g90_and_g91_shift_alike` | logical position (M114) unchanged, machine position shifted by the change in both modes |
| `survives_g28_g92_ztilt_forcemove` | `u` unchanged after each; next move carries the full `u` |
| `survives_job_end_and_start` | offset set in job 1 applies in job 2; job summary line |
| `console_allow_list` | `SET_GCODE_OFFSET` accepted during a print and while paused; `MOVE=1` refused there |
| `pause_change_resume` | change while paused; resume move lands at logical + new `u` |
| `limits` | adjust over `max-change` refused, default 0.5 without the node; set measured by difference; mixed set/adjust refused; travel limit refusal |
| `move_1_idle` | queues exactly the delta |
| `mesh_lookup_at_shifted_xy` | with a tilted mesh and fade, X offset changes the mesh value used; fade does not scale `u` |
| `homing_ignores_offset` | homing and probe-at positions identical with and without `u` |
| API / CLI / web | `gcode_offset.*` round trip and state document; `kiseki-cli offset` parse; web fixture and a button test (one request per click) |

## 9. Costs

Host only: three `f64` per session plus three per interpreter; one add per
move. No flash, RAM or wire cost on devices. CPU unmeasurable next to
planning.

## 10. Slices

| slice | content | crates | size |
|---|---|---|---|
| 1 | `u` cell, target rule, G92/M114/reset changes, `SET_GCODE_OFFSET`/`GET_GCODE_OFFSET`, `MOVE=1`, limits and config node, allow-list, job summary, simulator tests | `kiseki-gcode`, `kiseki-config`, `kiseki-printer` | ~400 lines + tests |
| 2 | API methods and state field, `kiseki-cli offset`, web buttons, user guide | `kiseki-api`, `kiseki-printer`, `kiseki-cli`, `web/`, `docs/user` | ~350 lines + tests |
| later | save offset to config (draft bean) | | |

## 11. Rejected alternatives

| alternative | why not |
|---|---|
| offset in the segment stream (shift already planned segments) | rewrites planned and shaped moves; breaks the queue's ownership of what is planned |
| true babystep: extra steps with no position accounting | breaks the bit-exact host mirror of device position |
| change the probe reference or mesh live | mixes calibration with a print-time nudge; homing would change meaning |

## 12. Decisions

User-decided 2026-12-03: everything in sections 1 to 7, and the four
points left open in the first round:

1. A change (Z, or X/Y) applies on the next move that names any of X, Y
   or Z, on all three axes (option A).
2. `machine.recover` keeps `u`.
3. Reconnect and config reload keep `u` ("keep it for now, may revisit").
4. Default `max-change` 0.5 mm without the node.

## 13. As built (ksk-d1rt, simulator only)

| part | where |
|---|---|
| the cell (`GcodeOffset`: `u` and `max-change` under one lock; `apply` checks a whole change, nothing changes on a refusal), `SET_GCODE_OFFSET` parsing, `format_offset` | `crates/kiseki-gcode/src/offset.rs` |
| target rule, G92, M114 (extra line `gcode offset X:.. Y:.. Z:..` when non-zero), G28 / force-move / Z tilt reset `offset_applied`, `GET_GCODE_OFFSET`, `MOVE=1` | `crates/kiseki-gcode/src/lib.rs` (`Interpreter::gcode_offset`, `offset_applied`, `in_job`) |
| job: shares the cell (`JobOptions::gcode_offset`), starts from the console's `offset_applied`, allow-list, summary line at the job's end | `crates/kiseki-gcode/src/job.rs` |
| `gcode-offset { max-change }` | `crates/kiseki-config/src/gcode_offset.rs` (range above 0 to 1000 mm) |
| daemon: one cell in `Shared`, given to every interpreter it makes; `max-change` set from the config at start and on reload; `gcode_offset.set`/`adjust` on the intake thread (immediate; an event in the log when the value changes); state field | `crates/kiseki-printer/src/core.rs` |
| API types `GcodeOffsetParams`, `GcodeOffsetState` | `crates/kiseki-api` |
| `kiseki-cli offset` | `crates/kiseki-cli/src/client.rs` |
| web `#/control`: offset line, Z buttons, X/Y entry with "Set XY" (Job panel) | `web/src/routes/Control.svelte`, `web/src/lib/control/view.svelte.ts` |

Differences from the design above:

- `SET_GCODE_OFFSET` as G-code travels the console path (`gcode.run`): it
  waits behind a running console command; during a job it is injected and
  runs between job lines. Only the API methods change the cell at once
  (section 4 called the G-code form immediate). DECIDED 2026-12-03 (user confirmed).
- `MOVE=1` is refused in any job interpreter (also from a line of the
  file). With an unhomed axis that has a pending change, `MOVE=1` refuses
  the whole command before anything is stored (atomic: the offset is
  unchanged, a retry cannot apply the change twice; fix round, review
  finding 1 and 4). DECIDED 2026-12-03 (user confirmed).
- `kiseki-cli offset` takes all axes of one call in one form (all adjust
  or all set): one request per call. DECIDED 2026-12-03 (user confirmed).
- Z tilt keeping `u` and `probe_point` ignoring it: tested on the Trident
  config (`ztilt_and_probe_point_ignore_the_offset`).

Tests: `crates/kiseki-gcode/tests/integration/gcode_offset.rs` (target rule G90/G91,
option A, E-only, X/Y; G28, G92, force-move, homing ignores; MOVE=1 (also unhomed, atomic); partial G28;
limits incl. config and travel; mesh at the shifted XY and unfaded; jobs:
across jobs, summary, console during print and pause, MOVE=1 refused),
`offset.rs` unit tests, `kiseki-config` `gcode_offset_node`,
`kiseki-printer` `control.rs` `gcode_offset_api_state_and_session_life`
(immediate during a dwell, state, refusal codes, console shares the cell,
estop + recover, reload, reconnect), `kiseki-cli` `offset_arguments`,
web `view.test.ts` (one request per click) and the API fixture.

## Beans

Implementation ksk-d1rt (feature), hardware test ksk-rzgv (hwtest 255), save-to-config follow-up ksk-kwnq (draft).

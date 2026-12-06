# Handoff: ksk-w4zz, resonance slice 1a (macro-readable limits and shapers, job-scoped shaper restore)

Branch `resonance-1a` (workspace `../kiseki-ws-resonance-1a`), on `main`
616e82002d9a. Bean ksk-w4zz completed; ksk-2xzs and ksk-di85 stay open.
Simulator only; no hardware-dependent claim, no hwtest bean.

## What is built

**Decision 9 recorded** (first commit): proposal status paragraph, 2.3
table, section 8 and item 9 of section 10 say DECIDED (a), user,
2026-12-06; the row in `docs/decisions.md` "Motion" as given; the bean's
"waits for" line removed.

**`kiseki-machine`** (`crates/kiseki-machine/src/machine.rs`, `queue.rs`):

- `Shapers { x, y }` (exported) and `Machine::shapers()`.
- `Machine::restore_shaping(saved: Shapers)`: equal to those in force:
  returns. Nothing queued or running (`!engine.active() &&
  pending.is_empty()`, the same test `set_shaping` uses at rest): sets
  `shaping.x`/`.y` under the machine and queue locks, recomputes `e_jump`,
  clears `advance_change`, bumps `shaping_gen` (a move being planned on
  another thread is planned again). Any state, Faulted and Shutdown
  included; no motion, no state change, no fault cleared, `stopped` (a
  stop left from an abort) not taken; not through `begin_drain`.
  Otherwise: sets `flush`/`kicked`, notifies, waits on the queue condvar
  (`Queue::wait_timeout`, virtual-time aware) up to 100 ms for `idle &&
  pending.is_empty()`, and loops. Pressure advance untouched.
- `Machine::last_queued_move() -> (u64, Option<f64>)`: a `moves_queued`
  counter (incremented where a move enters `pending`, the one place in
  `push_with`) and `last.v_max`.

**`kiseki-config`** (`src/macros/expr.rs`, `mod.rs`): new `StateRef`
variants `Toolhead(i)`, `LastMoveCruise`, `ShaperType(i)`,
`ShaperFrequency(i)`, `ShaperDamping(i)` and the name resolution
(including `config.kinematics.*` as constants, like `config.axes`); the
unknown-name message lists them. The brief placed the names in
`kiseki-gcode`; their resolution lives in the macro compiler in
`kiseki-config`, as for every `printer.` name (a deviation of location
only, no config syntax change).

**`kiseki-gcode`**: `macros.rs` reads them; `Interpreter::moves_before_job`
(new field, 0 outside a job); `job.rs` `Job::run` records `m.shapers()`
next to the first `reset_toolhead_limits` and sets `moves_before_job`;
at the end, right after the second `reset_toolhead_limits`, calls
`restore_shaping`; a failure is a `warning: input shapers not restored:`
output line; `moves_before_job` reset to 0 with `in_job`.

## Exit paths

`Job::run` has one end point (after `catch(|| r.main(..))`); every path
returns a `Flow` there:

| end | how it gets there | queue at the restore |
|---|---|---|
| done | `main` reaches EOF, `wait_idle` -> `Flow::Go` | drained: direct set |
| cancel (any wait: lines, macro steps, arc chords, heat and range waits, paused) | `Runner::cancel` -> `stop_motion` -> `Flow::Cancel` (or `Fail` if the stop errors) | stopped: direct set |
| G-code error, refused line, cold-extrusion stop | `Runner::fail` (`stop_motion` when Ready) -> `Flow::Fail` | stopped or dropped: direct set |
| abort (`machine.abort`) during motion | machine faults, queue dropped; the next queue call or `check`/`machine_stop` fails the job | dropped: direct set (test) |
| abort during a heat wait | the wait ends, machine Ready, nothing queued (the wait flushed) | empty: direct set |
| emergency stop (`Machine::halt`) | Faulted, queue dropped -> `Fail` | dropped: direct set (test) |
| device / thermal fault | Faulted, `drop_queue` -> `Fail` | dropped: direct set (test) |
| panic in the runner or `on_status` | `catch` -> `r.fail(..)` | stopped (Ready) or dropped |
| fails to start (machine not Ready) | `main` returns `Fail` before any line | nothing changed: no-op (test) |
| `WorldShutdown` panic (a virtual world ending, tests only) | `catch` resumes unwinding: no restore | irrelevant: the world is gone |
| daemon restart mid-job | no end point runs | every new `Machine` takes `Shaping::from_config` (`machine.rs`, `Inner` construction), so nothing a job set survives |

If a restore ever does wait (motion queued at the end, which no path above
leaves) and the wait is interrupted: a stop or fault empties the queue,
the next 100 ms look sees it and sets the shapers then; the wait has no
other exit except Shutdown with motion queued, which `shutdown`'s queue
drop rules out (it returns an error then). A queue that stops progressing
is faulted by the host stall watchdog, which also empties it.

## Macro names (exact definitions)

| name | value |
|---|---|
| `printer.toolhead.velocity` `.accel` `.square_corner_velocity` | `Machine::toolhead_limits()`: the limits for moves queued from now on (config's, or lower from `SET_VELOCITY_LIMIT`) |
| `printer.config.kinematics.max_velocity` `.max_accel` `.square_corner_velocity` | `cfg.kinematics`, constants fixed at config load |
| `printer.shaper.<x\|y>.type` | `zv`/`mzv`/`zvd`, `none` when off (string) |
| `printer.shaper.<x\|y>.frequency` `.damping` | Hz, ratio; error "no input shaper on X/Y" when off |
| `printer.last_move.cruise` | `MoveSpec::v_max` of the last move queued, mm/s: the feed the move was queued with capped by `move_spec`: toolhead velocity, per-axis velocity, shaping (`mixed_axis_caps`), extruder, step-rate, pressure-advance and segment-rate (`link_limit`) limits. Shaped moves: includes the shaping caps. Lookahead never raises it; a move too short to reach it peaks lower and this does not show it (1b's walls are long enough). A move planned again after a shaper change counts with the replanned value. Error "no move queued" before any move and after anything that forgets the queue tail (fault, homing, a single move, recovery); a clean stop keeps the last move still running. In a job: error "no move queued in this job yet" until the job has queued a move of its own (no stale value from the console or an earlier job). |

Unavailable values are errors, as `printer.heaters.<n>.temp` without a
reading.

## Deviations from section 2.3

- Name resolution sits in `kiseki-config` (see above).
- Accessors added: `shapers`, `restore_shaping`, `last_queued_move` (and
  `Shapers`); `last_queued_limits` kept unchanged.
- 2.3's tests for the tower macros are 1b's; 1a uses plain jobs with
  `SET_INPUT_SHAPER`.

## Choices for the user

1. A shaper change from outside the job while it runs is overwritten by
   the restore (the job restores what it recorded). In practice no path
   exists: console lines during a job go through the job's allow-list,
   which refuses `SET_INPUT_SHAPER`, and no API method sets shapers.
2. Frequency and damping of an axis without a shaper are an error, not 0.
3. `printer.last_move.cruise` is job-scoped (error until the job's own
   first move); outside a job it is the last move queued by anyone.
4. A failed restore is only a warning line in the job output (it cannot
   happen as built).
5. Pressure advance set inside a job still outlives the job (not part of
   decision 9; draft bean ksk-btil asks whether it should follow).

## Tests

`crates/kiseki-gcode/tests/job_shaper_restore.rs` (sim, virtual time;
console sets X `zvd` 33 Hz ζ 0.05 and Y `zv` 50 Hz, differing from the
config's X `mzv` 40):
`finished_job_restores_the_shapers_set_before_it`,
`job_that_changes_nothing_leaves_the_console_shapers`,
`cancelled_job_restores_the_shapers`, `aborted_job_restores_the_shapers`,
`emergency_stopped_job_restores_the_shapers`,
`faulted_job_restores_the_shapers` (thermistor short; nothing moves
after), `job_that_fails_to_start_leaves_the_shapers`,
`macro_reads_limits_shapers_and_cruise` (every name; cruise cut from 200
to 40 mm/s by `SET_VELOCITY_LIMIT`; errors before a move and for an axis
without shaper), `last_move_cruise_is_scoped_to_the_job`.
`crates/kiseki-machine/tests/shaping.rs`: `restore_shaping_faulted_and_idle`
(no wait, fault kept, advance kept, no steps),
`restore_shaping_waits_for_queued_motion`,
`restore_shaping_wait_ended_by_a_fault`.
Mutation check: with the restore call removed the five restore tests fail.

## Check results

- `cargo test-quick`: 1939 passed, 27 skipped (before the docs commit;
  docs-only changes since, plus the `Job::run` doc comment).
- Slow tests of the job area (`--profile gate`): `safety`
  motion/service thread panic, `abort_during_m109_turns_heaters_off`,
  `job` `range_wait_deadline_runs_through_pause_and_expires_while_paused`:
  4 passed.
- `cargo test --workspace --doc`: all ok.
- `cargo clippy --workspace --all-targets`: clean. `cargo fmt --check`:
  clean. thumbv6m build of the no_std crates: ok.
- Not run (as briefed): Miri, `cargo test-gate`, firmware block, web block.

## Untested

- The restore's waiting branch reached from a job end (no path leaves
  motion queued; covered only by the machine-level tests).
- Shutdown during a job before the restore.
- Concurrent shaper change by another thread during a job (no such path).

## What 1b can rely on

- Any `SET_INPUT_SHAPER` in a job (or a macro in it) is undone at the
  job's end on every path; the macros need not restore anything.
- `printer.job.state` (existing) to refuse running outside a job.
- `printer.toolhead.velocity`/`.accel` for `V_MAX` and `A` checks, and
  `printer.config.kinematics.*` for `v_j`.
- `printer.last_move.cruise` after a wall's `G1`: the speed the planner
  allows that wall, comparable with `V_i`; it errors before the job's
  first move.

## Commits

- `wvsrlwml` docs: decision 9 DECIDED (a)
- `wqnzswnp` slice 1a code and tests
- docs, bean and this note: the commit after these (bookmark
  `resonance-1a`).

## Fix round 1

Review: `kiseki-docs/reviews/ksk-w4zz-review.md` (5 minor, 3 notes).

1. Restore order: `restore_shaping` now runs after `all_off()` in `Job::run` (nothing else safety-related followed it; `clear_abort_after_command` stays after it as before). Test `heaters_are_off_before_the_shapers_come_back` added. It is a guard only: the restore never waits at a job end, so both happen in one virtual instant and the test also passes with the old order (checked by swapping them). The order is stated in a comment in `job.rs`. No deadline added.
2. `docs/user/07-supported-gcode.md`: "last until the host stops" now excepts `SET_VELOCITY_LIMIT` and `SET_INPUT_SHAPER` inside a print job.
3. A macro run as the job loses its `SET_INPUT_SHAPER` at its end: said in 07 (the row), 05 (shaper paragraph) and 12 (beside `print --run`).
4. Proposal title and 2.3 table row corrected (as built: `last_queued_move`).
5. ksk-2xzs slice 1a ticked; ksk-btil parent set to ksk-2xzs (the reviewer's choice; the epic's own parent is ksk-ppoi).
6. (note) `printer.last_move.cruise` includes the `M220` factor: added to the 12-macros row and to ksk-di85. Value unchanged.
7, 8. Notes, no action (reviewer: no test needed before landing).

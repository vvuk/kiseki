# Named heater commands and a standard macro library

Status: **PROPOSED**, not implemented (feature ksk-enc8; first slice ksk-sm2s).
The public spellings work even on a printer with no macros. The optional
KDL library puts typed, described actions in `macros.list`; it calls the
commands, not the reverse. No changes to M104/M109/M140/M190, device
firmware, protocol, sensor models, or the macro language. OPEN choices below.

## Command contract

| Command | Parameters (temperatures in °C) | Success |
|---|---|---|
| `SET_HEATER_TEMPERATURE` | Required `HEATER` (config name), `TARGET` (finite number, 0 through this heater's `max-target`, inclusive). | Set the named target without waiting for temperature. Zero means off. Not restricted to extruder and bed. File timing as M104; injected console timing as below. |
| `TEMPERATURE_WAIT` | Exactly one of `SENSOR` (standalone `temperature-sensor` name) or `HEATER` (heater name). Optional finite `MINIMUM` (default 0), `MAXIMUM` (omitted = +∞, not an accepted input literal). Negative bounds allowed; reject `MINIMUM > MAXIMUM` after defaulting. | Continue at the first valid current sample in the **closed** range; no dwell, tolerance, direction test or target requirement. With neither bound this still requires a reading ≥0. `HEATER=bed MAXIMUM=40` can wait for a switched-off bed to cool. Never set a target, rearm or request power in either form. |
| `TURN_OFF_HEATERS` | None. | Immediately zero **all** targets and command zero duty, not just hotend and bed. Idempotent; empty heater list succeeds. No fan, motor, motion, or fault reset. Not an emergency stop or an interlock against later commands. |

All three return **no ECHO/output lines** on success (normal command completion);
no progress spam from a wait. Failures are errors, not ECHOs. Command and
key casing follows `SET_FAN`; names are nonempty, exact, case-sensitive
strings, bare or quoted. Reject positional words, missing required keys,
duplicates (including different case), unknown keys, and empty values.
Numeric keys take an unquoted finite number (or a typed number in a macro
body); reject quoted numbers, strings, booleans, NaN and infinity. Do not
silently coerce a `Typed(String)` after rendering `ArgValue` to text.
Negative or excessive target is an error, never clamped; validate before
queueing/rearming. Existing thermal-state restrictions apply (Connected,
Configured, Ready); propagate a machine fault rather than report success.

* Both selectors or neither: `TEMPERATURE_WAIT: supply exactly one of SENSOR or HEATER`.
  Resolve **only** in the selected list: `no sensor '<name>' (sensors: <list>)`
  versus `no heater '<name>' (heaters: <list>)` (use existing backtick quoting;
  config order, `none` for an empty list). No fallback if the other kind exists.
* No first reading (`temp=None`, no diagnosed fault): wait, never substitute
  zero. A diagnosed standalone sensor fault errors immediately with name
  and reason; this is not itself a machine fault. A heater/device fault
  takes precedence over a cached value. Missing, stale or nonfinite samples
  from either source cannot satisfy a wait. On expiry report kind, name,
  range, duration and last reading or `no valid reading`. Do not continue
  the file. An idle console timeout does **not** turn off an unrelated
  heater (or the observed heater); normal failed-job cleanup still runs.

## Source, wait loop and stop behaviour

`kiseki-config/src/thermal.rs`: `HeaterConfig.sensor` is a `ThermalRef`
(device, board channel index, name), on the heater's own device, **not**
a reference to `SensorConfig`. That separate node claims its own input;
printer object names are unique. `Machine::temperatures()` exposes
`HeaterStatus { name, temp: Option<f64>, target, duty, resolution, control, hold }`;
`Machine::sensors()` exposes `SensorStatus { name, temp: Option<f64>, fault }`.
Use the same two reading paths as `StateRef::HeaterTemp`/`SensorTemp`
(`kiseki-config/src/macros/{mod,expr}.rs`, `kiseki-gcode/src/macros.rs`).
No search for a sensor node named like a heater; never compare `target`.

PROPOSED machine interface (`kiseki-machine/src/{machine,thermal,lib}.rs`):

* `TemperatureSource::{Sensor(String), Heater(String)}` and one
  `Machine::wait_temperature_range(source, minimum, maximum: Option<f64>, timeout)`
  returning elapsed seconds or `MachineError`. Unlike `TempWait`, its
  predicate has no target and no stability window. Validate range and
  positive timeout ≤1,800 s at the API boundary; shorter values useful for tests.
  Back it with a shared nonblocking begin/poll operation (validated kind/index,
  range, deadline) for the interpreter and job runner. Resolve once; under
  the machine lock check state and read just the selected status fields,
  rather than allocating either public status vector each poll. If needed
  stamp processed samples per source with host `Clock` time, invalidate on
  reconnect; reuse the cool-fan freshness limit (1 s). No polling device RPC.
* At command admission validate source and start one monotonic deadline
  (default 30 min, no G-code override). In a stream, put a flush/idle mark
  after preceding work so a read-ahead line cannot succeed against a
  pre-move sample. Split `wait_idle`'s existing flush/mark and completion
  check into a pollable ticket; count drain time in the deadline. No long
  uncancellable `wait_idle()` before entering the wait. With no queued work
  check the current reading immediately. Poll at most every 100 ms using
  `Machine::clock()`/`kiseki-time`, sleeping outside locks and no later than
  the deadline. Check stop/fault, then expiry, then predicate; no success
  after deadline. Check the flush's stopped/fault generation, not just `idle`.
* Normal interpreter and `Interpreter::run_macro`: poll machine abort,
  shutdown/fault and the caller's `macro_check` **inside** the wait (not
  only between yields); don't clear an abort on entry and lose a racing
  stop. Keep abort consumption/clearing at the owning command boundary.
  Explicit machine abort during a heat wait follows [thermal.md](thermal.md):
  all heaters off, error, no new fault. The wait predicate itself is read-only.
* In `kiseki-gcode/src/job.rs`, intercept the wait in `Runner::exec` (also
  used for file macro yields); drive the same poll operation, not the
  blocking method. Check job cancel first, service allowed console lines,
  refresh status, and handle pause/resume as in `wait_heater`. Unlike that
  heater-target loop do **not** restart the timeout on resume. While paused
  retain the original deadline and check expiry/abort/fault/cancel; use a
  deadline-aware paused loop. Pause drains motion before reporting Paused;
  no file advancement while paused. Describe `JobStatus.waiting` as the
  source being waited on; display `waiting for sensor chamber` or `waiting
  for heater bed`, not `heating` for a passive wait. Clear on every exit.
  `Runner::cancel` stops motion; normal cancel/fail cleanup turns heaters
  and free fans off. A fault keeps its existing shutdown policy. No following
  file/macro line executes on timeout, stop, cancellation or failed read.
* `Machine::turn_off_heaters(&self) -> Result<(), MachineError>`: serialize
  with target application under the inner lock; use `Inner::heaters_off` →
  `Thermal::all_off` (resets manual drive and controller/monitor state too).
  Don't reuse `job::Runner::all_off`: that also changes fans. Try zero duty
  on **every reachable** output, even after an earlier send fails. For the
  public command collect send/failed-link errors after clearing targets;
  current `all_off` discards send errors, so factor the pass to expose them
  without making fault/shutdown cleanup conditional on success. Success is
  not a physical acknowledgement. Device heater deadlines still apply.
* Previously queued heat must not undo all-off. Give thermal state an off
  generation; `queue_temperature` captures it under the validation lock,
  before releasing the lock to enqueue. Compare under the application lock
  before `apply_target`; older generation → successful no-op, including
  M104/M140. Advance on all-off; leave nonthermal queued work intact. A new
  explicit set after the cutoff may heat again. Do not promise this cutoff
  for ordinary single-heater set (existing behaviour, ksk-a82d).

Host loss: nothing to resume or persist. Device duty expires at its existing
report-relative deadline (2 s, device cap 3 s); a lost link is not evidence
of delivery. Existing machine fault, watchdog, thermal alarms and rearm
rules remain authoritative. Reconnect starts with zero targets and no
outstanding wait or runnable macro; no replay of queued heat or interrupted job.

## Dispatch and the KDL library

Add exactly `Command::NamedHeater { name: String, target: f64 }`,
`Command::TemperatureWait { source: TemperatureSource, minimum: f64, maximum: Option<f64> }`
and `Command::TurnOffHeaters` to `kiseki-gcode/src/lib.rs`. Register all
three public words in `kiseki_config::macros::BUILTIN_COMMANDS` **and** in
`parse_call`; `parse_line` and `MacroRun`'s typed `Yield::Command` then
reach identical validation. Builtin reservation intentionally makes a
pre-existing macro with a public command name a config-load error: rename it.
`WHILE` has a 100,000-pass budget, not a clock or a blocking primitive.

File/batch interpreter: named set uses `queue_temperature` as M104 (at the
line's print time, immediate if not Ready); off uses immediate all-off,
never a queued action. Ordinary idle daemon console finishes the line with
its existing drain. For a console command injected into a running job,
extend `Runner::console_command`: named set uses immediate `set_temperature`
with the **same extrusion-minimum refusal** as M104 while running/pausing.
Permit all-off when paused; while running/pausing refuse it if an extruder
heater would fail that same check at 0. Refusal affects no heater. Suggest
pause or cancel; estop remains separate. Refuse an injected wait while
running **or paused**, as for M109; do not block the job's console inbox.
Apply all rules to yielded commands as well as direct calls. This extends
the enumerated allow-list in [daemon-proposal.md](daemon-proposal.md) §16,
not its rule against injected waits.

PROPOSED `configs/macros/std.kdl`: `format-version 1`, then these three
`gcode-macro` nodes, each with description, visible (default), `group="heaters"`.
Default `restore-modes` is fine: none changes positioning/extrusion modes.

| Node | Typed parameters | Body contract (one builtin action; no ECHO) |
|---|---|---|
| `STD_SET_HEATER_TEMPERATURE` | required `HEATER` string, `TARGET` number min=0 | Forward both arguments to `SET_HEATER_TEMPERATURE`. |
| `STD_TEMPERATURE_WAIT` | `SENSOR` and `HEATER` strings default `""`; `MINIMUM` number default 0; `MAXIMUM` number default the largest macro decimal | IF exactly one selector is nonempty, forward that **one** selector and the range to `TEMPERATURE_WAIT`; otherwise ABORT with the exactly-one error. Empty means omitted in the wrapper only. |
| `STD_TURN_OFF_HEATERS` | none | Call `TURN_OFF_HEATERS`. |

Forward names as whole string-valued expressions, numbers as number-valued
expressions; never interpolate and re-lex a name as a command. The macro
number type has no infinity or optional value. Use numeric expression
default `"{79228162514264337593543950335}"` (96-bit mantissa, scale 0)
and omit MAXIMUM in the branch where it equals that value: indistinguishable
from an explicit macro maximum for any reportable temperature. The builtin
itself needs no sentinel. The wrapper accepts macro decimals; it need not
extend that type to cover all finite G-code `f64` literals.

Opt in with `include "../macros/std.kdl"` in a repo printer file, immediately
after `format-version 1`, before definitions; installed copies can use
`include "std.kdl"` and `--include-dir DIR`. `parse.rs::TOP_TYPES` already
contains both node types; `resolve` searches beside the including file
then include dirs, merges whole nodes, then compilation checks the combined
config. No implicit search, default include or parser change. Inline
`PA_TOWER` coexists; normal whole-node replacement/removal applies to an
included wrapper, never to a builtin. Do not edit a hardware config to
declare a fictitious chamber heater.

## Acceptance in deterministic virtual time

| Layer | Fixture / assertions |
|---|---|
| Config | Extend `crates/kiseki-config/tests/macros.rs` with a test-only layer including the Trident Octopus/EBB36 printer and shipped library. Keep `hotend`, `bed`, standalone `temperature-sensor "chamber"` (`main:T1`); add heater `chamber_heat` on unused `main:HE0`/`main:T0`. Its sensor is **not** `chamber`. Compile all wrappers; verify metadata, include order, opt-out, reserved-name errors, PA_TOWER coexistence on the Ender config. |
| Parser/expander | `kiseki-gcode/src/lib.rs` tests and `tests/macros.rs`: both selector variants, neither/both, empty/duplicate/wrong keys, quoting/case, missing target, negative target, reversed bounds, equal bounds, booleans, quoted/typed numeric strings, NaN/Inf. Confirm equivalent direct and typed macro dispatch, no success ECHO, and both wrapper branches including omitted maximum. |
| Machine | Extend `kiseki-machine/tests/{thermal,periph}.rs` with `World` + `SimPrinter`. Heat `chamber_heat`, wait on its attached reading; wait on independent `chamber` using controlled sensor plant input. Verify inclusivity at observed endpoints, immediate in-range, cooling with zero target, unchanged targets, initial None then sample, faulted sensor, stale/missing timeout for both kinds; wrong-kind lookups list only the chosen kind. Short test deadlines; interrupt before/after first poll. Reject target above max without changing previous target. All-off across devices, including already-off/no heaters; confirm targets, subsequently reported duties, unchanged fans, stale queued set suppressed, later new set allowed, partial-link error with remaining outputs attempted. |
| End to end | `kiseki-gcode/tests/job.rs`/`tests/macros.rs`: run `SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=45` → `TEMPERATURE_WAIT HEATER=chamber_heat MINIMUM=35 MAXIMUM=46` → `TEMPERATURE_WAIT SENSOR=chamber MINIMUM=20 MAXIMUM=30` → `TURN_OFF_HEATERS`. Arrange standalone ambient in-band; assert virtual elapsed time advances during first wait, temperature in-band before off, all targets zero **before** EOF cleanup (a following test macro checks state). Repeat via wrappers. A separate cold standalone probe crosses its range after a scheduled simulated change while the heater reading stays outside; no heater target changes. |
| Stop/clients | Extend `kiseki-gcode/tests/job_console.rs` and `kiseki-printer/tests/macros.rs`: bare and wrapped commands in idle console, job and injection; extrusion refusal, pause/resume, cancel and machine abort during drain and during range wait, machine fault, shutdown/restart. Assert no post-wait marker on failure, Cancelled vs Failed, console responsive, paused deadline not reset. Use a capped loop, machine clock, no wall sleeps. Existing host-loss tests remain the device backstop. |

## Costs and slices

Device delta: 0 bytes flash/RAM, no new endpoint/message/field or tick work.
Wait: 0 extra device reads, ≤10 host polls/s plus entry, constant work
per poll once resolved. Off: one existing zero-duty send attempt per
reachable heater, O(heaters). Host state: one generation per thermal set
and captured generation per queued target (8 bytes each with `u64`), one
freshness timestamp per source and one wait ticket per active wait. Total
host RAM, binary size, CPU time and framed wire bytes unmeasured.

| Slice, in landing order | Independently testable output | Rough changed lines incl. tests |
|---|---|---:|
| 1. Machine (ksk-sm2s) | `kiseki-machine`: passive two-source poll/wait, interruptible drain ticket, checked all-off and queue cutoff; thermal/periph tests. Safety-critical review. | 250–450 |
| 2. G-code | `kiseki-gcode`, `kiseki-config` reserved list, `kiseki-printer` only for stop plumbing as needed: parser/dispatch, job lifecycle, injection, diagnostics and parser/job tests. | 250–400 |
| 3. Library | `configs/macros/std.kdl`, test-only config layer, `kiseki-config` load tests and `kiseki-gcode` wrapper tests. | 80–160 |
| 4. Integration and guides | Simulator console/job regressions, user G-code/macro guides, thermal and daemon docs; record as built and remaining hardware verification separately. | 120–220 |

## As built

## Decisions needed from the user

1. Reserve the three public names as builtins and use `STD_` names for the macros? **Yes**; unlike public macro wrappers over private commands, builtins work without a library include.
2. Require a number for `TARGET` (and range bounds), rejecting quoted numbers and typed strings? **Yes**; avoids silently treating a name or string expression as a temperature.
3. Use a fixed 30-minute range-wait deadline, including queue drain and pause, with no command override? **Yes**; a chamber can heat slowly, but pause/resume must not renew the bound.
4. Treat range timeout as an error rather than continue, without changing targets in the wait itself? **Yes**; a file must not pass an unmet prerequisite, and failed-job cleanup already handles outputs.
5. Make all-off one immediate machine operation invalidating older queued targets, not a per-name interpreter loop? **Yes**; an earlier file line must not silently turn heat back on.
6. Ship `std.kdl` as an explicit include rather than load it for every printer? **Yes**; the UI actions are optional and existing configs need not acquire three macro names.
7. Extend the during-job console allow-list for named set and all-off only under the existing extrusion guard, never for waits? **Yes**; the new spellings should not bypass the same safety check or block the runner.

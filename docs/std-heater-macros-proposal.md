# Three builtin heater commands

Status: **Built on the simulator, all three slices; not run on hardware**
(feature ksk-enc8; hardware tests 259 to 261).
The three public names are builtins available to every printer, from the
console and from job G-code. No config changes, macro library or wrappers
are required or shipped. M104/M109/M140/M190, device firmware, protocol,
sensor models and the macro language remain unchanged.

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
  (fixed 30 min for G-code, no override). In a stream, put a flush/idle mark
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
  `Peripherals::all_off` (resets manual drive and controller/monitor state too).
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

## Builtin dispatch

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

## Acceptance in deterministic virtual time

| Layer | Fixture / assertions |
|---|---|
| Config | Load a test-only layer over the Trident printer (Manta M8P V2.0 + EBB36 since ksk-jszm; it was the Octopus/EBB36 example): keep `hotend`, `bed`, standalone `temperature-sensor "chamber"` (`main:TH1`); add heater `chamber_heat` on unused `main:HE1`/`main:TH0`. Its sensor is **not** `chamber`. In `crates/kiseki-config/tests/macros.rs` verify that a config macro cannot claim any of the three builtin names. |
| Parser/expander | `kiseki-gcode/src/lib.rs` tests and `tests/macros.rs`: both selector variants, neither/both, empty/duplicate/wrong keys, quoting/case, missing target, negative target, omitted/equal/reversed bounds, booleans, quoted/typed numeric strings, NaN/Inf. Confirm equivalent direct and typed macro dispatch and no success ECHO. |
| Machine | Extend `kiseki-machine/tests/{thermal,periph}.rs` with `World` + `SimPrinter`. Heat `chamber_heat`, wait on its attached reading; wait on independent `chamber` using controlled sensor plant input. Verify inclusivity at observed endpoints, immediate in-range, cooling with zero target, unchanged targets, initial None then sample, faulted sensor, stale/missing timeout for both kinds; wrong-kind lookups list only the chosen kind. Short test deadlines; interrupt before/after first poll. Reject target above max without changing previous target. All-off across devices, including already-off/no heaters; confirm targets, subsequently reported duties, unchanged fans, stale queued set suppressed, later new set allowed, partial-link error with remaining outputs attempted. |
| End to end | `kiseki-gcode/tests/integration/job.rs`: run `SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=45` → `TEMPERATURE_WAIT HEATER=chamber_heat MINIMUM=35 MAXIMUM=46` → `TEMPERATURE_WAIT SENSOR=chamber MINIMUM=20 MAXIMUM=30` → `TURN_OFF_HEATERS`. Arrange standalone ambient in-band; assert virtual elapsed time advances during first wait, temperature in-band before off, all targets zero **before** EOF cleanup (a following test macro checks state). A separate cold standalone probe crosses its range after a scheduled simulated change while the heater reading stays outside; no heater target changes. |
| Stop/clients | Extend `kiseki-gcode/tests/integration/job_console.rs` and `kiseki-printer/tests/integration/macros.rs`: exercise builtins in idle console, job and injection; extrusion refusal, pause/resume, cancel and machine abort during drain and during range wait, machine fault, shutdown/restart. Assert no post-wait marker on failure, Cancelled vs Failed, console responsive, paused deadline not reset. Use a capped loop, machine clock, no wall sleeps. Existing host-loss tests remain the device backstop. |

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
| 2. G-code (ksk-3wzc) | `kiseki-gcode`, `kiseki-config` reserved list, `kiseki-printer` only for stop plumbing as needed: parser/dispatch, job lifecycle, injection, diagnostics and parser/job tests. | 250–400 |
| 3. Integration and guides (ksk-ivoo) | End-to-end simulator console/job tests, user G-code guide, thermal and daemon docs; record as built and remaining hardware verification separately. | 90–160 |

## As built

**Slice 1, machine (ksk-sm2s).** In `kiseki-machine`, exported from the
crate root:

* `TemperatureSource::{Sensor(String), Heater(String)}`; `RangeWait`;
  `RANGE_WAIT_MAX` (1800 s), `RANGE_WAIT_POLL` (100 ms).
* `Machine::begin_temperature_range(source, minimum, maximum: Option<f64>,
  timeout) -> Result<RangeWait, MachineError>`: validates finite bounds,
  `minimum <= maximum`, `0 < timeout <= 1800 s`; resolves the name in the
  chosen kind only (`no sensor `x` (sensors: a, b)` /
  `no heater `x` (heaters: a, b)`, `none` when empty: the heater lookup
  used everywhere now says `none` too); starts the deadline; then
  `begin_drain` (the deadline covers the drain).
* `Machine::poll_temperature_range(&mut RangeWait) -> Result<Option<f64>,
  MachineError>`: nonblocking, `Some(seconds)` on success. Order: the abort
  flag (if the drain is still pending, the poll first gives it up to 2 s,
  returning not-yet, to report the stop the abort causes in queued motion;
  then the flag and that stop are consumed, `RangeWait::aborted()` is set
  and the error is `wait for <kind> `<name>` aborted`: the abort was meant
  for this wait, as for the heat wait; `clear_abort` keeps it raised while
  a halt is pending; fix round), machine state (Connected,
  Configured, Ready), a pending thermal alarm, a diagnosed standalone
  sensor fault (`temperature-sensor `x`: <reason>`, not a machine fault),
  the source device's failed link, the drain's stop or fault; then the
  deadline; then the reading. A reading counts only after the drain, finite,
  from a report at most 1 s old and, when work was queued at the start,
  stamped at or after the host-clock moment the poll first saw the drain
  complete, the clock read again after that poll returns (with nothing queued, the current reading counts at once): `HeaterRt::seen`/`SensorRt::seen` are host
  `Clock` stamps written as each report is processed (a new `Peripherals`, so
  none, after reconnect). The expiry error is `<kind> `<name>` did not read
  <a to b °C | at least a °C> within <s> s (last <t> °C | no valid reading)`.
  `RangeWait::sleep_for(now)` gives the sleep to the next poll (100 ms, never
  past the deadline).
* `Machine::wait_temperature_range(...) -> Result<f64, MachineError>`: the
  blocking loop over the two, sleeping on the machine clock outside the
  lock. It owns its command, so on an abort it does what an aborted heat
  wait does: every heater off, an error (`... aborted;
  every heater turned off`); the poll consumed the flag. It does not clear
  an abort on entry.
* `Machine::begin_drain() -> Result<DrainTicket, MachineError>` and
  `Machine::poll_drain(&DrainTicket) -> Result<bool, MachineError>`:
  `wait_idle`'s flush/mark and its completion check, split; `wait_idle` is
  now `begin_drain` plus its old wait. `poll_drain` errors when the queue's
  fault generation moved (a stop or fault dropped the queue) or the machine
  is Faulted or Shut down.
* `Machine::turn_off_heaters() -> Result<(), MachineError>`: under the
  machine lock, `Inner::heaters_off_checked` -> `Peripherals::all_off_checked`
  (`all_off`, used by every fault and shutdown, is the same pass with its
  errors dropped): targets 0, manual drive, controller and monitor reset,
  a zero-duty send attempted on every heater whose link has not failed,
  whatever earlier sends did; the off generation advances. The pass runs in
  every state; outside Connected/Configured/Ready the state is then the
  error; otherwise the unsent heaters are (`every heater target set to 0;
  zero duty not sent to: device `d`: heater `h`: <why>; ...`). Fans untouched.
* Queue cutoff: `Peripherals::off_gen`; `queue_temperature` reads it under the
  machine lock with its checks and the queued action drops the target
  (`Ok`) when the generation has moved by the time it runs (the motion
  thread holds the machine lock there). Other queued items are untouched.
* Fixture for all three slices: `configs/sim/trident-chamber-heat.kdl`
  (`include`s `trident-manta-extras.kdl`, the Trident example with its
  simulator-only fans and sensors; adds `chamber_heat` on `main:HE1` /
  `main:TH0` since ksk-jszm (`main:HE0` / `main:T0` on the Octopus
  before), max-target 80 °C). Tests: `kiseki-machine/tests/integration/thermal.rs`
  (`range_wait_*`, `turn_off_heaters_*`,
  `named_target_above_max_keeps_the_previous_one`) and unit tests
  `machine::range_tests`.
* Not exercised end to end: a heater with no first reading and a stale
  reading on a healthy machine. In the simulator a stalled heater
  thermistor faults its device and a silent device faults the machine; the
  freshness and finiteness rule is a unit test, and the silent-device test
  checks that the last in-range reading never satisfies a wait. A wait
  right after connect times out with `no valid reading`
  (`range_wait_with_no_reading_yet_names_it`); a report from before the
  drain completed never satisfies it
  (`range_wait_ignores_reports_from_before_the_drain_completed`).
* `turn_off_heaters` with a real link failure (a severed simulated link):
  the machine faults on the lost link within one reader wait, so the error
  a caller sees is the fault naming the device, and every heater on the
  other devices is sent zero duty
  (`turn_off_heaters_after_a_real_link_failure_turns_off_the_rest`). The
  per-heater "zero duty not sent to" list appears only in the window
  between a failed send and the fault: the hub refuses a send on a port it
  has already marked failed (that path is the `link failed` branch), and
  a send error on a not-yet-failed port is a race the simulator cannot
  produce deterministically, so the `set_heater` error mapping in
  `Peripherals::all_off_checked` has no test. There is no test hook.
* Fix round tests: `range_wait_abort_before_and_after_the_first_poll`
  (the poll consumes the flag), `range_wait_abort_during_the_drain_consumes_the_queue_stop`
  (the dwell is ended, not run on; the next `wait_idle` and wait succeed;
  Ready, no fault).

**Slice 2, G-code (ksk-3wzc).** In `kiseki-gcode` and `kiseki-config`:

* `Command::NamedHeater { name, target }`, `Command::TemperatureWait {
  source, minimum, maximum }`, `Command::TurnOffHeaters`; the three words
  are in `BUILTIN_COMMANDS` (a config macro of that name is a load error)
  and in `parse_call`, so a console or file line and a macro's typed
  `Yield::Command` meet the same checks (`heater_params` in `lib.rs`).
  Command and keys in any case; a key twice in any case, an unknown key, a
  bare word or an empty value is an error. `HEATER`/`SENSOR` take a bare,
  quoted or typed string (a macro's typed string value is accepted as a
  name), kept exactly; a typed number or boolean is
  refused (`SENSOR is a name, got the number `1``). `TARGET`, `MINIMUM`,
  `MAXIMUM` take unquoted text that parses as a finite number (Rust
  `f64` syntax: exponent forms such as `1e2`, a leading `+`, `.5` and `5.`
  are accepted; `inf`/`nan` parse but are refused as not finite), or a typed
  number; a quoted value (`TARGET is a number parameter and a quoted value
  is a string; ...`), a typed string or boolean (`TARGET must be a number,
  got the string `50``), NaN or infinity (`must be a finite number in °C`)
  is refused. A negative `TARGET` is refused at parse (`TARGET must be 0
  (off) or above`); above `max-target` by the machine before anything is
  queued. `MINIMUM` defaults to 0; `MINIMUM > MAXIMUM` is refused
  (`MINIMUM a °C is above MAXIMUM b °C`). `TURN_OFF_HEATERS` with any
  parameter: `takes no parameters`. No output on success.
* Interpreter (`Interpreter::execute`: idle console, `gcode.batch`, the
  one-shot modes, `Interpreter::run_macro`): named set is
  `queue_temperature` as M104; all-off is `turn_off_heaters` at once. The
  wait is `begin_temperature_range` with `RANGE_WAIT_MAX` (30 min, the
  drain included) and `poll_temperature_range` on the machine clock; before
  each poll, unless the machine abort flag is raised, it asks
  `Interpreter::macro_check` (the daemon's `machine.abort` mark and its
  shutdown). A stop from the check, a poll that ended on the abort
  (`RangeWait::aborted`), or a `begin_temperature_range` error that is the
  drain's queue stop (`MachineError::Thermal`) with the abort flag raised
  (an abort that stopped queued motion before the wait began; a refused
  name or range, a bad state or a fault is reported as itself, fix round)
  turns every heater off and errors (`wait for heater `bed`
  aborted; every heater turned off`, or `... stopped (<why>); ...` for a
  check stop without the machine flag), no fault. The poll consumes the
  flag (and the queue stop) it acted on, except when the 2 s settle ran
  out without the drain reporting its stop: then the flag is left raised
  so the owning boundary (console line end, macro check) still sees it and
  the queued motion is not left running. The begin-error branch clears it
  with `clear_abort_after_command`. After an abort during the drain the
  heaters go off when the wait returns, so up to about 2 s after the
  abort.
  Any other poll error (timeout, fault, sensor fault) is returned as it is.
* Job runner: `Runner::exec` intercepts the wait (file lines and file
  macro yields), starts the deadline, sets `JobStatus.waiting` (in this slice
  to `sensor <name>` / `heater <name>`; changed in slice 3 to display
  text, see below), and polls every 100 ms with cancel, console lines and pause
  looked at first. A pause in the wait is Pausing until the queue is idle,
  then Paused; every pass still polls, so the original deadline expires
  while paused and fails the job; resume goes on with that deadline. Any
  poll error fails the job (its cleanup: heaters and free fans off unless
  faulted); cancel is Cancelled; no later line is read. `Job::run` ends
  with `clear_abort_after_command` after its cleanup: an abort raised
  during a job ends with the job (as a console line's ends with the line),
  so no later console command inherits it. `waiting` is
  cleared and the status refreshed on every exit. The `JobStatus` wire
  shape is unchanged (`waiting` stays a string).
* Console lines injected into a job (`Runner::console_command`, also for
  a console macro's yields): named set at once (`set_temperature`), refused
  below the extruder heater's extrusion minimum while running or pausing,
  as M104; all-off at once when paused, refused while running or pausing
  if the extruder's heater has an extrusion minimum (`TURN_OFF_HEATERS
  while the job prints: heater `hotend` at 0 °C is below the extrusion
  minimum (170 °C), ...; pause the job first, or cancel it`), changing
  nothing; `TEMPERATURE_WAIT` refused while running or paused
  (`TEMPERATURE_WAIT waits: not from the console while a job prints or is
  paused`). daemon-proposal §16's table lists them.
* Tests: `kiseki-gcode` lib `heater_builtins_parse`,
  `heater_builtins_typed_values`; `tests/macros.rs`
  `heater_builtins_from_a_macro_match_direct_lines`,
  `interpreter_range_wait_stops_on_the_check_and_on_abort`; `tests/job.rs`
  `range_wait_in_a_job_names_its_source_and_clears_it`,
  `range_wait_deadline_runs_through_pause_and_expires_while_paused` (slow
  list: 30 virtual minutes), `cancel_during_a_range_wait`,
  `abort_during_the_drain_and_during_the_wait` (Ready, queue idle, flag
  consumed), and from the fix round `console_wait_after_an_aborted_job_succeeds`,
  `drain_abort_leaves_no_queue_stop_for_the_next_drain`,
  `abort_before_an_interpreter_wait_turns_heaters_off`,
  `interpreter_wait_abort_with_a_check_reads_aborted`; `tests/job_console.rs`
  `injected_heater_builtins_follow_the_extrusion_guard`,
  `a_console_macro_yielding_heater_builtins_obeys_the_guard`;
  `kiseki-config` `names_and_calls`.
* Left for slice 3, done there: the "End to end" row, `kiseki-printer`
  client tests, the user guides, and the display text of `waiting` (this
  slice had `JobStatus::line` tell a range wait from an M109 by a
  `sensor `/`heater ` prefix, and the other consumers prefix `heating`).

**Slice 3, integration and guides (ksk-ivoo).**

* Status text: `JobStatus.waiting` (in `kiseki-gcode`, the API's
  `JobStatus` and the telemetry `JobSnap`) now holds the display text,
  set where the wait starts: `heating hotend` for an M109/M190, `waiting
  for sensor chamber` / `waiting for heater bed` for a range wait.
  `JobStatus::line`, `kiseki-api`'s text summary, the `kiseki-cli` TUI, the
  `kiseki-monitor` TUI and the web monitor and control pages print it as it is, with no prefix of
  their own; nothing parses it, so a heater named `sensor x` no longer
  displays as a range wait (review nit 7). The wire shape is unchanged
  (`waiting` stays a string or null); its content changed: a client that
  read it as a bare heater name now gets `heating <name>`.
* End to end (`kiseki-gcode/tests/integration/job.rs`): `heater_commands_end_to_end`
  (the four-line job of the acceptance row, then a config test macro
  `CHECK_STATE` echoing every target and both readings before the
  end-of-file cleanup: targets `0 0 0`, the heater still in band, the
  chamber 20 to 30 °C; virtual time passes in the first wait),
  `cold_standalone_sensor_crosses_its_range_on_a_scheduled_change` (the
  chamber plant set to 5 °C, a wait for 40 to 60 °C, the plant moved to
  50 °C at 5 s: the wait ends within 2 s of it; the heater's readings, all
  outside the range, never end it; targets unchanged).
* Daemon (`kiseki-printer/tests/integration/macros.rs`, the chamber fixture under the
  daemon): `heater_builtins_in_the_idle_console` (success with no output,
  the errors of each kind), `heater_builtins_in_a_job_with_injection_and_pause`
  (injected refusals and accepts during the job's wait, pause shows the
  wait, all-off when paused, the wait waits on after resume until a new
  set), `cancel_during_job_waits_and_abort_refused` (cancel in the wait
  and in its drain: Cancelled, no marker line, heaters off, a console
  wait succeeds), `machine_abort_during_a_console_wait` (the `aborted`
  text, every heater off, Idle, the next wait succeeds),
  `machine_fault_during_a_job_wait` (Failed, Faulted, no line after the
  wait, targets 0, recover and a console wait),
  `reconnect_and_shutdown_during_a_console_wait`.
* What the daemon does that the contract did not say: `machine.abort` is
  refused while a job prints or is paused (`job.cancel` ends a job), so
  an abort during a job's drain or wait happens only through the
  machine (the `kiseki-gcode` job tests); `session.reconnect` asked
  during a console wait is queued behind the line and runs once the line
  ends (an abort ends it); a daemon shutdown during a console wait
  answers the line and ends within the 1.5 s halt bound.
* Not repeated under the daemon: the paused deadline (the 30-minute slow
  test in `kiseki-gcode`), the console wait timeout (30 min). Injection
  at the job level is `kiseki-gcode/tests/integration/job_console.rs` (slice 2).
* Guides: user guide "Supported G-code", "Any heater or sensor by name",
  and "Running Kiseki", "What the console accepts during a print"; `docs/thermal.md` "Machine and
  G-code".
* Hardware: tests 259 (named set and range wait, hotend and bed), 260
  (all-off removes power, no reheat from a queued target), 261 (aborted
  wait). None run.

## User decisions (confirmed)

1. Reserve `SET_HEATER_TEMPERATURE`, `TEMPERATURE_WAIT` and `TURN_OFF_HEATERS` as builtins. Ship no macro library or aliases.
2. `TARGET`, `MINIMUM` and `MAXIMUM` require unquoted finite numbers; quoted numbers and typed strings are errors.
3. A range wait reads exactly one source: `SENSOR` reads a standalone sensor; `HEATER` reads the heater's attached thermistor even at target zero. Neither form sets a target. The fixed 30-minute deadline includes queue drain and pause, cannot be overridden, and is not renewed on resume.
4. Timeout is an error. The wait leaves every target unchanged; an enclosing failed job still performs its normal cleanup.
5. All-off is one immediate machine operation. Its generation cutoff invalidates older queued targets so an earlier line cannot reheat a heater.
6. During a job, injected named set and all-off follow the existing extrusion guard. An injected range wait is refused while printing or paused.

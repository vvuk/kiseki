# Explicit actions apart from the G-code stream (proposal, K-682)

Status: design decided 2026-12-12 (user: the direction of 2026-12-11,
the decisions of 2026-12-12 and the four recommendations of section 13;
decision 7 on 2026-12-13, its outcome on 2026-12-15). All four slices
built: slice 1 (K-683, output actions, simulator only, section 14),
slice 2 (K-685, speed and flow factors, section 15), slice 3 (K-684, CLI
words, section 9) and slice 4 (K-686, web controls, section 16). Plan
K-PLAN-16.

## 1. The problem

The daemon has one command thread and one FIFO command queue
(the daemon's command intake). Typed `fan.set` and
`heater.set_target` calls are routed like G-code
(`crates/kiseki-printer/src/core.rs`, `intake`, arm
`Call::HeaterSetTarget | Call::FanSet`):

| daemon state | today's path | effect |
|---|---|---|
| no job | queued in the command FIFO behind any `gcode.run` | a `fan.set` sent while a `LOAD_FILAMENT` macro (web Macros panel, `gcode.run`) sits in its `M109` runs only after the macro **and its motion** end |
| job printing or paused | `typed_line` turns it into `SET_FAN` / `SET_HEATER_TEMPERATURE`, `inject_typed` hands it to the job runner | runs at the runner's next look (between lines, macro steps, arc chords, every 100 ms of a wait): prompt |

The speed and flow factors (`M220`/`M221`) are fields of each
`Interpreter` (`crates/kiseki-gcode/src/lib.rs`, `speed_factor`,
`flow_factor`): only a G-code line on the right stream reaches them, and a
job starts from a fresh interpreter. The live G-code offset is already
outside the streams: one `GcodeOffset` cell per daemon session
(`crates/kiseki-gcode/src/offset.rs`), shared by the console interpreter
and every job's, written by `gcode_offset.set`/`adjust` at intake and read
at each planned move.

## 2. User direction

- **The split is by how the request arrives** (DECIDED 2026-12-12). A
  G-code line, from `gcode.run`, `gcode.batch`, a macro or a file, stays in
  its stream in strict order: `M109` then `SET_FAN` means the fan after the
  wait, and `M106` typed in the console is a G-code line like any other.
  The console path does NOT get the job's inbox serving for G-code lines
  (DECIDED 2026-12-11: it would reorder the stream).
- **An action is a typed API call** (and the CLI word that sends it). It
  acts on the machine promptly, outside every stream, whether the printer
  is idle, inside a console command or macro, or inside a job (DECIDED
  2026-12-11/12).
- **The file is the print's plan** (DECIDED 2026-12-12, decision 2 of the
  first draft). An action acts now; stream targets already on the
  print-time queue (up to about 2 s ahead) still apply when their time
  comes. The user cannot see where the print is in the file, so a revert
  after 1.5 s is no different from one after 3 s. The first draft's
  per-output counters are dropped; K-148's heater and fan part is declined
  on that ground (section 7).
- **`kiseki-cli` is as featureful as the web UI** (DECIDED 2026-12-12,
  standing requirement; section 9).

## 3. The model

| | stream | action |
|---|---|---|
| what | ordered G-code and the typed calls that are G-code with a name: `gcode.run`, `gcode.batch`, job files, macros, `machine.home`, `machine.jog`, `machine.force_move`, `probe.at`, `heater.calibrate`, `heater.off_all`, ... | a typed call that sets an output or a live factor: `fan.set`, `heater.set_target`, `gcode_offset.set`/`adjust`, `factors.set` (speed, flow); later perhaps `led.set` |
| order | strict, per stream | FIFO per kind of action (section 4); against a stream, by when each is applied |
| state it touches | interpreter (modal state, position) and machine | machine outputs or the session's shared cells, never an interpreter's own fields |
| answered | when it and its motion have ended | when it is applied |

Already outside the streams, unchanged: `estop`, `machine.abort`,
`machine.skip_dwell`, `job.pause`/`resume`/`cancel`, `queue.clear`.
Not changed: `heater.off_all` stays queued and idle-only (user decision
2026-12-07). Console G-code lines during a job keep the job injection of the daemon (they are the console's stream,
joining the job between its lines in their order).

## 4. Where actions run (decision 1, DECIDED 2026-12-12)

Actions touch two kinds of state, and they need different things:

| target | lock it needs | written by |
|---|---|---|
| fan duty, heater target | the machine lock (the setter may re-arm a heater over the link) | `Machine::set_fan`, `Machine::set_temperature` (through a conditional variant, section 6) |
| G-code offset, speed factor, flow factor | a small mutex of a shared cell, never the machine lock | the cell's `apply`; every interpreter reads the cell when it plans a move (section 5) |

**DECIDED (user, 2026-12-12): a hybrid.**

- **Cells at intake.** The speed and flow factors move out of
  `Interpreter` into a second session cell, `MotionFactors`, built like
  `GcodeOffset` (section 5). `factors.set` and `gcode_offset.set`/`adjust`
  are applied at intake.
- **Machine outputs on a `daemon-actions` thread.** It has its own bounded
  FIFO (16; full: `busy`). It takes one action at a time, checks it
  (section 6) and calls the conditional setters, which take the machine
  lock for the check and the set together. The thread is spawned with
  `clock.spawn("daemon-actions", ..)`, as `daemon-command` is, and blocks
  on its inbox through `kiseki-time`. A panic in it halts the machine and
  ends the daemon like any daemon thread (the same fatal path; its name
  joins `inject_panic`'s list; slice 1 tests it).

**Rule for the intake** (every action arm, slices 1 and 2): the intake
never takes the machine lock. It answers a cell action from the cell. It
publishes with `refresh(false, ..)` or a publisher kick, never
`refresh(true, ..)`, which reads `Machine::status()`, `fans()` and
`eddy_probe_session()` under the machine lock. It reads state from the
published snapshot and `live`, never `Machine::state()` or `status()`.
K-705 made `main` keep this rule: the `gcode_offset.*` and
`job.exclude_object` arms publish with `refresh(false, ..)`, and a
console line refused on the intake (job ended, its inbox full, or
cancelled by `estop` or `queue.clear`) no longer reads
`Machine::state()` for its answer; the rule is written on `intake` in
`crates/kiseki-printer/src/core.rs` and pinned by
`gcode_offset_and_estop_answered_while_a_homing_holds_the_machine`
(`tests/integration/control.rs`) and
`exclude_queue_clear_and_estop_answered_while_the_job_homes`
(`tests/integration/exclude_object.rs`). K-685 (factors) builds on the
corrected pattern. K-683's console line and event for `gcode_offset.*`
must not bring the lock back. The rule also binds every other thread,
`daemon-actions` included (K-782): the lock order is machine lock first, then any daemon
`std` lock or job handle lock (`live`, `eddy`, `published`, `clients`,
`queue`, a job's `status`, ... are examples); none waits for the machine
lock while holding one, or the intake would wait behind it. K-782 made the command thread
keep it (`config.reload` and `session.reconnect` read the new machine's
state under `live`); `estop_answered_while_*_waits_for_the_machine`
(`tests/integration/control.rs`) pin it with a test thread holding the
machine lock.

**What holds the machine lock.** An output action waits for the lock. A
cell action never does.

| operation | machine lock | an output action sent meanwhile |
|---|---|---|
| console `M109`/`M190`, `TEMPERATURE_WAIT`, a dwell | released between 100 ms looks | applied at once |
| motion drain after a console line (`wait_idle`, a macro's moves) | queue lock only | applied at once |
| `heater.calibrate` | per 250 ms read | applied at once, except its own heater and fan (refused, section 6) |
| `resonance.measure` | per pass | applied at once |
| a job's lines | per line | applied at once |
| homing (`home_moved`: every axis, both approaches, the Z `xy-position` move, eddy Z homing), `probe.at`, Z tilt (every pass, correction and re-home), bed mesh (every point), eddy calibration start and accept sweeps, a single `move_to`/`force_move` | **held for the whole operation** (`machine.rs` `home_moved`, `z_tilt_adjust`, `bed_mesh_calibrate_area`, `probe_point`, `eddy_probe_calibrate_start`/`_accept_with`) | applied when the operation ends: seconds for a homing, minutes for a switch-probe mesh |

What the caller sees while an output action waits: no answer yet. The
request is outstanding. The web control page shows the control as busy
(its per-method `isBusy`) and shows the answer when it comes; the CLI
word waits for the answer. More than 16 waiting actions are answered
`busy`. During a job this is no worse than today (the runner serves its
inbox between lines and, since K-819, while it drains at the end of the
file or before a flush command; a mesh in the start G-code is one line).
Decision 7 (DECIDED 2026-12-13, outcome 2026-12-15): fan and heater
actions do not act during homing and probing; they wait for the whole
operation, as built. The machine lock is not released between homing
axes or probe points (K-726 cancelled).

The alternatives as weighed for decision 1:

| | hybrid (DECIDED) | command-thread check points | everything on `daemon-actions` |
|---|---|---|---|
| factors and offset | intake, at once; the interpreter reads the cell per planned move, whatever the command thread is doing | factors stay interpreter fields; served at check points only | the thread writes the cells: one extra hop, no gain |
| console waits, motion drain | outputs at once | needs `wait_temperature` and `wait_idle` turned into hooked polls in `kiseki-machine` | as hybrid |
| homing, probing, Z tilt, mesh, eddy sweeps | outputs when the operation ends; cells at once | nothing served | as hybrid |
| `heater.calibrate`, `resonance.measure` | outputs at once between lock holds | not served unless each gets a hook | as hybrid |
| job | at once; the runner no longer serves typed calls | the runner's existing points | as hybrid |
| cost | one thread, one cell type (a copy of `GcodeOffset`) | callbacks through `kiseki-machine`'s blocking calls, gaps still left | one thread |

Why the hybrid (recommended, then decided): moving the factors into a
cell is what makes them reachable during a long command without a check
point. The offset already shows the pattern: `offset.rs` documents that a
change applies on the next planned move and rewrites nothing already
planned. Outputs need the machine lock in any design; the thread gets it
whenever the running operation lets go of it.

Correctness of the output thread running beside the command thread:
`set_temperature` and `set_fan` already run from a thread other than the
motion thread (the job runner) and take the machine lock themselves. The
interpreter keeps no copy of a target or a duty (`begin_wait`,
`format_temps` read live values). The thread holds no daemon lock while
it takes the machine lock (a caller's lock, then the machine's: the rule
of `calibrate_run`); everything the conditional set checks under the
machine lock is an atomic or a value passed in.

## 5. Speed and flow factors as a shared cell

| item | design |
|---|---|
| cell | `kiseki_gcode::MotionFactors` (clone shares the value): `speed`, `flow`, each a factor (1 = 100 %; as built: percent, see section 15), range 1..1000 % as `M220`/`M221` today |
| owner | one per daemon session, as `GcodeOffset`; the console interpreter and each job's interpreter get a clone; a default interpreter (one-shot modes) has its own |
| writers | `M220 S`/`M221 S` lines of any stream (when the line is read), the job's injected console `M220`/`M221` (unchanged path), `factors.set {speed?, flow?}` (percent) at intake |
| reader | `Interpreter::linear` (which calls `Machine::queue_move`) reads the cell once per call: feed times `speed` for moves with X/Y/Z, positive E with X/Y/Z times `flow` (today's rule, `lib.rs` `linear`) |
| arcs | every chord of a `G2`/`G3` goes through `linear`, so a factor change applies from the next chord. This differs on purpose from the offset, which is taken once per arc (a mid-arc offset would bend the arc's geometry; a factor only changes speed and flow) |
| effect | from the next move the interpreter plans; moves already planned (the lookahead and commit window, about 2 s of motion; as built: can be tens of seconds for long slow moves, section 15) keep the old value. At the nozzle a change shows after that window |
| last writer | by the order of writes: an `M220` read after a `factors.set` overrides it, and the other way round. No print-time queue is involved (factors act at plan time), so the "file is the plan" rule has nothing to drop |
| lifetime | reset to 100 % when a job starts and when it ends (decision 6, DECIDED 2026-12-12) |
| model | a `factors` object (`speed`, `flow` in percent) in the object model, published on change by a kick (section 4's intake rule); the `motion` and `gcode_offset` objects are unchanged |

The G-code offset needs no change of structure: `gcode_offset.set`/`adjust`
are actions already, and Z offset adjustment is `gcode_offset.adjust {z}`.
The changes are the console line and the event of section 8, and the
intake rule of section 4 (K-705).

## 6. Fan and heater actions

| call | path | refusals (nothing changed) |
|---|---|---|
| `heater.set_target {heater, target}` | conditional `set_temperature` on `daemon-actions` (immediate, re-arms a disarmed heater) | unknown heater (`bad-request`); outside `0..=max-target` (`refused`); the extrusion-minimum rule; the heater a calibration drives (`refused`); a stop since intake (below) |
| `fan.set {fan, duty}` | conditional `set_fan` on `daemon-actions` | unknown fan, duty outside 0..1 (`bad-request`); a fan bound by `with-motors` or `cool` (`refused`, as today); the fan a calibration drives (`refused`); an emergency stop since intake |

`typed_line`, `inject_typed` and the `ConsoleRoute::Job` arm for typed
calls are removed. The job runner's allow-list keeps its own
`SET_FAN`/`SET_HEATER_TEMPERATURE`/`M104`/`M106` rows: those are G-code
lines from the console.

**The conditional set.** One `Machine` call per output action. Under a
single machine-lock hold it checks, in order, then sets:

1. the machine's thermal state (as today: faulted or shut down refuses);
2. the calibration guard: a heater under a calibration's manual drive, or
   the fan that calibration records with, is refused `refused`. This is a
   machine rule: `calibrate_heater_with` marks both under the lock when
   it starts and clears them when it ends. So the guard holds whatever
   the order in which the actions thread and the command thread get the
   lock (a check at intake alone would race a `heater.calibrate` queued
   behind a homing);
3. the stop check: a caller-supplied condition that reads only atomics
   (`estop_seq`, the stop epoch, the daemon's `stopping` flag; below);
4. the extrusion-minimum crossing, against the heater's target as it is
   under this lock hold (a print-time target from the file may have
   landed since intake).

**Extrusion minimum** (DECIDED 2026-12-12). An action is refused only if
it takes an extruder heater's **target** from at or above its
`min-extrude-temp` to below it. Below the minimum already, any lower
target is allowed. "Target" and not the measured temperature is the
coordinator's reading of the decision. Where it applies (decision 3,
DECIDED): while a job prints (running or pausing) or a queued command
other than a job runs (a console line, batch, macro, homing, ...); never
idle or paused. The actions thread reads that daemon state (`live`, the
queue) just before the conditional set, outside the machine lock (lock
order). It passes the result in, and the target comparison is made under
the lock. A command that starts in the gap between that read and the set
is not seen. The cost is one missed refusal; the machine's cold-extrusion
check at commit still faults a cold extruding move, so no heater is left
in an unsafe state by it. The refusal names the way out:
"... below the extrusion minimum while `<command>` runs; `machine.abort`
ends it".

Console lines are not changed by this: the job runner keeps its own rule
for console `M104`/`SET_HEATER_TEMPERATURE` during a print (any target
below the minimum refused). The decision speaks of actions. Only the
code that looks up the extruder's minimum is shared.

**Waits on the heater an action changes.**

| wait | action | effect |
|---|---|---|
| console or job `M109`/`M190` | new target > 0 | the wait waits for the new target (DECIDED 2026-12-12; for jobs since 2026-12-01). Both waits read the live target every 100 ms, so the console path needs no change, only a test. Two consequences of the existing waits, the same on both paths: the timeout still counts from the wait's start, so a late raise can time out (heater then turned off); and the wait compares `abs(t - target)`, so lowering the target below the current temperature during a heat-only `M109 S` makes it wait for cooling |
| same | target 0 | console: the line fails `thermal` ("no target to wait for"), the macro or batch ends there, no fault; job: `failed` ("turned off while waiting"). For an extruder heater from at or above its minimum the crossing rule refuses this while the command runs, so in practice only the bed's wait can be ended this way; `machine.abort` ends a hotend's |
| `TEMPERATURE_WAIT` (range, read-only) | any | unchanged: the range is what it waits for; its own timeout or `machine.abort` ends it |

A stream's own later target wins: `M109 S220` read after a
`heater.set_target 230` sets 220 when it runs (its `begin_wait` sets the
target after the drain).

**Stops since intake** (decision 5, DECIDED 2026-12-12, extended to the
emergency stop). Each output action records two counters at intake:

| counter | bumped by | when | drops |
|---|---|---|---|
| `estop_seq` (exists: every queued command records it) | `estop`, a fatal daemon stop (`fatal`) | as today | every output action recorded before: fans, lowering and raises |
| stop epoch (new atomic) | `machine.abort`, `job.cancel`, `heater.off_all` | only when the stop is accepted: an abort answered `Signalled` (not `Nothing` or `NotAbortable`, and not refused during a job); a cancel that told the job to cancel (not refused); an all-off accepted at intake. An abort of any running command counts, homing included (the decided rule names `machine.abort` without exception) | heater raises recorded before (a target above the heater's current target); lowering and fans go on |

A dropped action is answered `cancelled` ("overtaken by machine.abort",
"... by an emergency stop"). Sound by order: each stop bumps its counter
on the intake before it acts. Its heaters-off (abort of a heat wait, the
cancel's cleanup, the all-off, the halt) needs the machine lock. So a set
that saw the old counters under the lock comes before that heaters-off,
which then turns it off. This also closes the window of an `estop`
followed by a `machine.recover` before a waiting action gets the lock:
`estop_seq` has changed, so the action is dropped, whatever the lock's
fairness.

A raise recorded after a `job.cancel` or `heater.off_all` was accepted
but applied before the cancel's cleanup or the queued all-off runs is
answered OK and turned off a moment later by that stop. This is correct
by order (the stop came first and runs last); the answer says only that
the set was made.

## 7. Queued stream targets: the file is the plan (K-148)

Unchanged from today and now DECIDED (2026-12-12): a stream's
`M104`/`M140`/`M106`/`SET_FAN`/`SET_LED` is applied at print time
(`queue_temperature`, `queue_fan`), up to about 2 s after the line was
read. A target queued before an action still lands after it. An action
sets the output now; the file's next target (queued or not) sets it
again. The daemon's rule "the file is the
print's plan" stands.

K-148: its heater and fan part ("drop queued targets older than a console
change") is declined on this ground. Its two other ideas become their own
issues: pressure advance from the console during a print (K-693, module
motion) and parking and filament moves while paused (K-694). K-148 is
closed as won't-do.

## 8. Refusals, answers, console lines and events

**By state** (at intake from the published snapshot and `live`, never the
machine lock or `Machine::state()`; then the conditional set's checks of
section 6):

| state | `fan.set`, `heater.set_target` | `factors.set`, `gcode_offset.*` |
|---|---|---|
| config-error, no-device, connecting, shutdown | `state` | applied (a cell; as `gcode_offset.*` today) |
| emergency stop latched | `state` ("machine.recover first") | applied |
| faulted (as last published) | `fault` (the conditional set refuses thermal sets in any case; the fault turned heaters off) | applied |
| idle, a console command running, printing, paused | runs | applied |
| eddy calibration session open | runs, as today | applied |
| `heater.calibrate` running | refused for its heater and its fan only, by the machine's calibration guard under the lock (section 6); other outputs run | applied |

**Stop, restart, host loss.** `estop`: the halt first, then the output
actions still in the inbox are answered `cancelled` and counted in its
`dropped`; one already taken by the thread and waiting for the machine
lock is dropped by its `estop_seq` (section 6). `queue.clear` does not
touch actions. On daemon shutdown the inbox is closed and its actions
answered `cancelled`. The thread is joined before the machine shuts
down. An action still waiting for the machine lock when shutdown begins
is checked against the daemon's `stopping` flag inside the conditional
set (one more atomic of the stop check) or meets a shut-down machine:
answered `cancelled` or `state`, never applied after the shutdown's
heaters-off. An action taken before a `machine.recover`,
`session.reconnect` or `config.reload` and still waiting when it runs is
dropped (`cancelled`, section 14 "Stops"); others take the current
machine (`s.machine()`), and with none they are answered `state`. The cells reset with the daemon
session, as the offset does. A client that disconnects after sending
still has its action run. Host loss: nothing new.

**Answer.** Outputs: `OutputResult {output: [], machine}`, as today.
`factors.set`: the new factors. `gcode_offset.*`: unchanged (the new
offset).

**Console line and event** (DECIDED 2026-12-12: each action gets both).
Every action, applied or refused, makes one entry on the `console` topic,
with the client id and a line naming the call, e.g. `fan.set part 0.50`,
`heater.set_target hotend 210`, `factors.set speed=90`,
`gcode_offset.adjust z=+0.02`. A refusal carries the error, as a console
line's does. An applied action that changed something also makes one
`info` event (`fan.set by client 3: part 50 %`), as `gcode_offset.*`
already does. A slider sends once, on release (section 10), so neither
log floods.

## 9. CLI, and parity with the web UI

**Requirement** (DECIDED 2026-12-12): every capability of the web pages
has a `kiseki-cli` word. A web feature without a word is a gap with its
own issue.

**Action words** (slice 3, K-684):

| word | call |
|---|---|
| `heater set NAME TARGET`, `heater off NAME` | `heater.set_target` (off: 0) |
| `fan set NAME DUTY` (0..1 or `N%`) | `fan.set` |
| `offset z+MM` etc. (exists) | `gcode_offset.adjust`/`set` |
| `speed [PCT]`, `flow [PCT]` (none: show) | `factors.set`; shown from the `factors` object |

As built (K-684): `heater set|off`, `fan set`, `speed` and `flow` as
specified; DUTY is `0..1` or `N%`, PCT is a number or `N%`, 1..=1000
(parsed in the client, so a bad value never reaches the daemon). No
argument to `speed`/`flow` reads `objects.get factors`. The immediate
check is `client::is_immediate(line)` / `immediate_line(line)` (a line,
not a word, since `heater calibrate` is queued but `heater set` is
immediate; `speed` and `flow` are immediate with or without a number). A
malformed immediate line is reported at once and is not queued. The words
`fan`, `speed` and `flow` joined `kiseki_config::macros::CLIENT_WORDS`.

In `console` and `tui` these words go into `IMMEDIATE`: they are sent at
once even while a typed line is still running, as `abort` and `pause` are.
Otherwise the console client would hold them back behind the macro and
lose the point of an action.

**Inventory** (web pages `web/src/routes/`, `web/src/lib/control/`,
`web/src/lib/calibration/` against `crates/kiseki-cli`, 2026-12-12):

| web capability | API | CLI |
|---|---|---|
| state, temperatures, positions, endstops, object model | `objects.*`, `state.get`, `machine.endstops` | `status`, `temps`, `endstops`, `model` |
| estop, abort, skip dwell, clear queue, enable, release, recover, reconnect, reload | immediate and queued calls | the same words |
| home all, per axis | `machine.home` | `home [x] [y] [z]` |
| jog X/Y/Z, extrude/retract | `machine.jog` | **missing** (`force-move` is a different tool): K-687 |
| heater target, heater off | `heater.set_target` | **missing**: K-684 (this proposal) |
| all heaters off | `heater.off_all` | **missing**: K-688 |
| fan slider | `fan.set` | **missing**: K-684 |
| G-code offset (Z buttons, X/Y set) | `gcode_offset.*` | `offset` |
| speed and flow factors | `factors.set` (new) | K-684 with K-685 |
| files list, upload, delete, print, macro job | `files.*`, `PUT`, `job.start` | `files`, `upload`, `delete`, `print`, `print --run` |
| file download | `GET /api/files/NAME` | **missing**: K-690 |
| macros panel (list with parameter form, run) | `macros.list`, `gcode.run` | run: `gcode`; list: **missing**: K-689 |
| job pause/resume/cancel, objects, exclude, plate view | `job.*` | `pause`, `resume`, `cancel`, `objects`, `exclude` (a list, no plate drawing: covered) |
| console, event log | `gcode.run`, `log.get`, topics | `console`, `tui`, `log` |
| eddy calibration procedure | `eddy.*` | `eddy` |
| resonance check, measure, apply; accelerometer record | `resonance.*`, `accel.*` | `resonance`, `accel record` |
| resonance spectra plot | `resonance.last` | text result only: **missing** the plotted series: K-692 |
| monitor plots and history | `/monitor/*` | `monitor` |
| use from another machine (WebSocket, token) | TCP port | Unix socket only, except `monitor`: **missing**: K-691 |
| login, theme | page only | n/a |

## 10. Web

- **Sliders** (DECIDED 2026-12-12): a slider sends on release only, never
  while dragging. The speed, flow and fan sliders share one component for
  this, `web/src/lib/control/ReleaseSlider.svelte` (section 16, K-821).
- **New controls** (slice 4, K-686): speed and flow factors on
  `#/control`, sent on release, enabled idle, printing and paused (as
  heat), showing the `factors` object. The Z offset keeps its per-click
  buttons (one request per click).
- The heater and fan controls already send typed calls; they now answer
  promptly during a macro's waits and moves, and when a homing or probing
  operation ends (section 4), showing busy until then. The Macros panel is unchanged: a macro is a
  stream (`gcode.run`).

## 11. Tests (simulator, virtual time)

Daemon integration tests in `crates/kiseki-printer/tests/integration/`,
simulated Ender 3 (an extruder heater with a minimum, a bed, a part fan):

| test | pins |
|---|---|
| `stream_order_is_kept_around_a_wait` | a console macro `M109 S200` then `SET_FAN FAN=part SPEED=1`: the fan stays 0 until the wait ends; a `gcode.run M106` sent during the wait runs after the macro |
| `fan_set_acts_during_a_console_m109` | `fan.set` during a macro's `M109`: applied and answered within 250 ms, the macro still waiting |
| `fan_set_acts_during_a_macros_motion` | the same during the `wait_idle` drain of a macro's long move |
| `console_m109_waits_for_the_actions_target` | a raise during a console `M109` lengthens the wait; the bed to 0 during `M190` fails the line `thermal`, no fault |
| `extrusion_minimum_crossing` | while a macro runs and while printing: 210 to 150 refused (the message names `machine.abort` for a command, `job.pause` or `job.cancel` for a job), 150 to 100 allowed, 210 to 180 allowed; idle and paused: 210 to 0 allowed; a console `M104 S100` during a print still refused by the runner's rule |
| `actions_during_a_job` | `fan.set`, `heater.set_target` printing and paused: within 250 ms with over 500 ms queued; the job's motor steps identical to the plain job |
| `file_targets_queued_before_an_action_still_apply` | pins the file-is-the-plan rule: the file's queued `M104 S200`, then an action to 210, then 200 at its print time |
| `factors_set_during_a_console_move_applies_to_later_moves` | a macro of many moves and an arc, `factors.set speed=50` midway: moves planned before keep their speed, later ones are half, the arc's later chords too; an `M220` read later overrides |
| `factors_during_a_job_and_their_lifetime` | `factors.set` while printing, the injected `M221`, reset at job start and end (decision 6) |
| `actions_make_console_lines_and_events` | one `console` entry per action, applied or refused; one event per applied change |
| `intake_stays_free_during_a_homing` (K-705 regression, slices 1 and 2) | during a homing (or a test hook holding the machine lock): `gcode_offset.adjust`, then `factors.set`, then `estop`: all three answered at once, the halt within today's bound |
| `outputs_wait_for_a_whole_homing`, `outputs_wait_for_a_bed_mesh` | `fan.set` during a multi-axis homing and during a bed mesh (and Z tilt): answered only when the operation ends, then applied; `factors.set` at once meanwhile |
| `raise_overtaken_by_abort_is_dropped` (decision 5) | a test hook holds the action between intake and apply; `machine.abort` during a heat wait: `cancelled`, heaters stay 0; an abort answered `Nothing` bumps nothing (the raise applies) |
| `in_flight_action_across_estop_and_recover` | an action held on the hook, `estop`, `machine.recover`, release: `cancelled` by `estop_seq`, fan and heater untouched |
| `action_racing_heater_calibrate` | an action held on the hook, `heater.calibrate` started, release: `refused` by the machine's guard; target and fan untouched; after the run the heater is left as the calibration leaves it |
| `actions_refused_by_state` | latched: `state`; faulted: `fault`; eddy session: runs; cells applied in every state |
| `actions_inbox_full_is_busy` | 17 actions while a homing holds the lock: the 17th answered `busy` |
| `shutdown_with_an_action_waiting_for_the_lock` | shutdown while an action waits behind a homing: answered once (`cancelled` or `state`), not applied, the thread joined |
| `actions_thread_panic_halts` | `inject_panic("daemon-actions")`: the machine halts and the daemon ends as for the other threads |

`kiseki-gcode` unit tests: the `MotionFactors` cell (range, sharing, the
read per planned move). `kiseki-cli` tests for the new words, including
immediate sending in the console. Web tests: the controls send once, on
release.

## 12. Costs and build plan

| cost | estimate |
|---|---|
| devices, flash, wire, `SCHEMA_HASH` | none (host only) |
| host RAM | one thread (default stack), an inbox of at most 16 calls, one small cell |
| host CPU | one thread wake per output action; one uncontended mutex per planned move for the factors (the offset already takes one); unmeasured, negligible |
| latency | cells: at intake. Outputs: the machine lock's next free moment, which is the end of the running machine operation that holds it (section 4): seconds for a homing, minutes for a switch-probe mesh; at once during waits, motion drains, calibration and measurement |
| API | `factors.set` (new, action class), the `factors` object; `fan.set`, `heater.set_target`, `gcode_offset.*` reclassed as actions |

| slice | issue | crates | what | rough size |
|---|---|---|---|---|
| 1 | K-683 | `kiseki-api` (the action class), `kiseki-machine` (conditional set, calibration guard), `kiseki-printer`, `kiseki-gcode` | `daemon-actions` thread with the fatal and panic path; `fan.set`, `heater.set_target` through it in every state; the conditional set; crossing rule; `estop_seq` and stop epoch; console line and event per action (also `gcode_offset.*`, keeping section 4's intake rule); `typed_line`/`inject_typed` removed; tests; the daemon design text updated. Checks: `check-host.sh`, `check-web.sh` (`kiseki-api` changed) | 500-700 lines, as much in tests |
| 2 | K-685 | `kiseki-gcode`, `kiseki-api`, `kiseki-printer` | `MotionFactors` cell read in `linear`, `factors.set`, the `factors` object, lifetime (decision 6), tests. Depends on K-705 or its corrected pattern. Checks: `check-host.sh`, `check-web.sh` (a new object kind) | 250-400 lines |
| 3 | K-684 | `kiseki-cli` | `heater set/off`, `fan set`, `speed`, `flow`, immediate in the console; tests, user guide | 200-300 lines |
| 4 | K-686 | `web` | speed and flow controls, sent on release | 150-250 lines |
| later | none yet | all | `led.set` as an output action: with the thread in place it is one more arm plus the API, CLI and web surfaces; still optional | 300-500 lines |

CLI parity gaps outside this proposal: K-687 (jog), K-688 (heater
off-all), K-689 (macros), K-690 (download), K-691 (TCP and token), K-692
(resonance spectra as CSV).

Hardware test for slice 1 on the Ender 3: during `LOAD_FILAMENT`'s
`M109`, `fan.set` from the web page turns the part fan within a second,
and a `heater.set_target` raise of the hotend takes effect within a
second and lengthens the wait (the re-arm goes over the link from the
second thread while the command thread polls).

## 13. Decisions

Decisions 1, 3, 5 and 6: DECIDED by the user, 2026-12-12 (the
recommendation (a) of each); the CLI words of section 9 confirmed.
Decision 7: DECIDED by the user, 2026-12-13 (a), and settled
2026-12-15: actions do not act during homing and probing (K-726, the
lock release, cancelled).

1. **Where actions run.** (a) Hybrid: the cells (offset, speed, flow)
   are written at intake and read per planned move; fan and heater go to
   a `daemon-actions` thread. (b) Check points on the command thread, with
   the factors kept in the interpreter. (c) Everything on the
   `daemon-actions` thread. **Decided (a):** the cell is what lets a
   factor reach a running command without a check point (the offset
   already works so), and the thread covers every long operation that
   releases the machine lock with no hooks in `kiseki-machine`.
3. **Where the extrusion-minimum crossing rule applies.** (a) While a job
   prints or any queued command other than a job runs; never idle or
   paused. (b) Always, idle included. (c) Only while a job prints.
   **Decided (a):** a running macro may extrude next, so its heater must
   not drop below the minimum; idle and paused have nothing extruding, and
   (b) would stop a user switching a hot, idle hotend off.
5. **A heater raise overtaken by a stop.** (a) A stop epoch bumped by
   `machine.abort`, `job.cancel` and `heater.off_all`: a raise received
   before the stop is dropped and answered `cancelled`. (b) Apply in
   arrival order, no check. **Decided (a):** otherwise an aborted
   heat-up can be followed by a reheat that the abort did not see.
6. **Lifetime of the speed and flow factors.** (a) Reset to 100 % when a
   job starts and when it ends. (b) As today: reset at job start, kept
   after it (the console inherits the job's). (c) Never reset within a
   daemon session, as the G-code offset. **Decided (a):** every print
   starts at the rate its file assumes, and a print's tuning does not
   silently slow later console work.
7. **Outputs during homing and probing** (from the review of
   2026-12-12; DECIDED (a) 2026-12-13, K-726 filed as an evaluation;
   settled 2026-12-15, K-726 cancelled). A whole homing, `probe.at`, Z
   tilt, bed mesh and the eddy
   sweeps hold the machine lock from start to end, so a `fan.set` or
   `heater.set_target` sent meanwhile waits until the operation ends
   (section 4). (a) Accept it for these slices, and file an issue to
   release the machine lock between homing axes and between probe points
   in `kiseki-machine`. That would also shorten the publisher's stale
   looks, and the wait of `estop`'s halt for the lock. (b) Accept it, no
   issue. (c) Make the lock release part of slice 1. **Decided (a):**
   the wait is no worse than today for a job, and a fan change during a
   mesh is a convenience. The release touches every probing path and
   wants its own design and review, so it should not delay the actions
   that already work during waits and macros. **Outcome (user,
   2026-12-15):** fan and heater actions should not act during homing and
   probing at all. The machine lock stays held for the whole operation
   and actions wait until it ends, as built in K-683; the lock release
   (K-726) is not pursued.

## 14. As built: slice 1 (K-683)

Simulator only; the hardware check is hwtest 406 (K-814) on the Ender 3.

**Where.** `crates/kiseki-printer/src/core.rs`: `action_intake` (the
intake arm of `fan.set` and `heater.set_target`), `actions_loop` (the
`daemon-actions` thread, spawned and guarded like the other daemon
threads, named in `inject_panic`, joined with the intake and the
publisher at shutdown before the machine is closed), `apply_action`,
`crossing_context`, `action_answer`. `crates/kiseki-machine`:
`Machine::set_temperature_action`, `Machine::set_fan_action`
(`ActionCheck`, `ActionSet`), `Machine::extrusion_minimum` (the lookup the
job runner's console rule now uses too), the calibration mark
`Peripherals::calibrating` set and cleared by `calibrate_heater_with`
under the machine lock. `kiseki-api`: `Class::Action` for `fan.set`,
`heater.set_target`, `gcode_offset.set`/`adjust`.

**Intake.** Refusals from the published snapshot and `live` only:
emergency stop latched `state` ("machine.recover first"), faulted `fault`,
config error, no device, connecting or shut down `state`; then the name
and range against the machine's config (unknown name or a fan duty
outside 0..1 `bad-request`, a target outside `0..=max-target` `refused`).
Accepted actions carry `estop_seq` and the stop epoch as read at intake.
The inbox holds 16 including the one being applied; more: `busy`.
During shutdown: `cancelled`.

**Stops.** `Shared::estop_gen` is `Live::estop_seq` as an atomic, stored
under `live` with every bump (estop, a failed thread, a fault held at
bring-up). `Shared::stop_epoch` is bumped on the intake by a
`machine.abort` that marks a running abortable command (the
`signalled` answer), a `job.cancel` that tells the job to cancel, and a
`heater.off_all` accepted into the queue, each before it acts. `estop`
answers the actions still in the inbox `cancelled` after its halt and
counts them in `dropped`. `Shared::recover_gen` is bumped on the command
thread when a `machine.recover`, `session.reconnect` or `config.reload`
starts, before it takes the machine lock: an action taken before it is
dropped whatever its direction ("overtaken by machine.recover,
session.reconnect or config.reload"). A machine fault is not one of
section 6's stops: the thermal-state check refuses while the fault lasts,
and this counter keeps a request made before the fault (or for the
replaced machine) off the recovered one (review finding of the fix
round).

**The conditional set**, in this order under one lock hold: the name and
limits; the stop check (`estop_gen` changed, the daemon `stopping`,
`recover_gen` changed, or for a raise the stop epoch changed:
`cancelled`); the thermal state;
the calibration guard; the extrusion-minimum crossing against the target
as it is under the lock. Deviation from section 6's order: the stop check
comes before the thermal state, so an action overtaken by an `estop` (or
by the shutdown) is answered `cancelled` whatever state the stop left
(after a halt the state check would otherwise answer `fault`).

**Crossing context.** Read on the actions thread before the machine lock:
a job not paused and not final, else the queued command running and not
yet answered (the rule `heater.off_all` uses for "running"). Paused or
idle: none. The refusal names the way out that works: "heater `hotend`
from 180 °C to 150 °C: below the extrusion minimum (170 °C) while
`gcode.run` runs; machine.abort ends it", and during a job "... while the
job prints; job.pause or job.cancel first" (`machine.abort` is refused
while a job prints or is paused).

**Raise during a cancel.** A raise sent after an accepted `job.cancel`,
while the job still cancels, is applied and answered OK, then turned off
by the cancel's cleanup (section 6, last paragraph): the safe direction,
left as designed.

**Answers, console, events.** `OutputResult {output: [], machine}` after a
`refresh(true, ..)` on the actions thread (no daemon lock held), so the
answer follows the state it caused. Every action, applied or refused
(intake, thread, estop drain, shutdown), makes one `console` entry: `fan.set
part 0.50`, `heater.set_target hotend 210`, `gcode_offset.adjust z=+0.02`,
`gcode_offset.set z=0.1`, with the error when refused. An applied change
makes an `info` event: `fan.set by client 3: part 50 %`,
`heater.set_target by client 3: hotend 210 °C`; `gcode_offset.*` keep
theirs. Setting the same value again makes the console entry but no event.

**Removed.** `typed_line`, `inject_typed`, the command thread's arms for
the two calls. The job runner's allow-list is unchanged.

**Tests** (`crates/kiseki-printer/tests/integration/actions.rs`):
`stream_order_is_kept_around_a_wait`, `actions_during_a_console_heat_wait`
(the fan during a console `M109`, a raise lengthening the wait, the bed to
0 failing `M190` without a fault), `fan_set_acts_during_a_consoles_motion`,
`extrusion_minimum_crossing`, `actions_during_a_job`,
`file_targets_queued_before_an_action_still_apply`,
`actions_make_console_lines_and_events`, `intake_stays_free_during_a_homing`,
`outputs_wait_for_a_whole_homing`, `raise_overtaken_by_abort_is_dropped`,
`in_flight_action_across_estop_and_recover`,
`action_racing_heater_calibrate`, `actions_refused_by_state`,
`actions_inbox_full_is_busy`, `shutdown_with_an_action_waiting_for_the_lock`,
`shutdown_drops_a_held_raise_with_no_fault_on_the_way` (the `stopping`
check), `raise_overtaken_by_job_cancel_is_dropped` (the cancel's epoch
bump), `raise_across_fault_and_recover_is_dropped` (`recover_gen`);
`fatal.rs` `a_panic_in_the_actions_thread_halts_the_machine_and_calls_the_exit_hook`;
`control_page.rs` `actions_around_a_queued_off_all`. A test hook
(`DaemonHandle::hold_actions`, feature `test-hooks`) holds the next action
between intake and set.

**Not done in this slice.** `outputs_wait_for_a_bed_mesh` (and Z tilt):
the simulated Ender 3 fixture probes with an uncalibrated eddy probe, so
only the homing is tested; the mesh and Z tilt hold the same lock the same
way. `actions_during_a_job` checks the job ends `done`, not that its motor
steps equal the plain job's.

## 15. As built: slice 2 (K-685)

Simulator only; nothing in it depends on hardware (the factors act at plan
time on the host, as `M220`/`M221` did), so it has no hwtest.

**Where.** `crates/kiseki-gcode/src/factors.rs`: `MotionFactors` (the
cell; clones share it), `Factors` (speed and flow in percent, kept as
given so 90 reads back as 90; `speed_ratio`/`flow_ratio` for the
planner). `Interpreter::factors` replaces the `speed_factor` and
`flow_factor` fields; `M220 S`/`M221 S` write the cell when executed;
`Interpreter::linear` reads it once per call. `JobOptions::factors` hands
the session's cell to the job; `Job::run` resets it at its start and
before the final state on every end (done, failed, cancelled, a panic).
`crates/kiseki-printer/src/core.rs`: `Shared::factors` (one per daemon
session, kept across `machine.recover`, `session.reconnect` and
`config.reload`, as the offset), given to the console interpreter (also
the one a reconnect or reload makes) and to every job; the `FactorsSet`
arm on the intake. `kiseki-api`: `Call::FactorsSet` (`factors.set`,
`Class::Action`), `FactorsParams`, `FactorsState`, the `factors` object
kind (`FactorsObj`, unit `percent`) with `factors.set` as its method.
`kiseki-config` lists the `factors` id for macros; a macro reads
`printer.factors.speed`/`.flow` from the interpreter's cell (an `M220`
earlier in the macro is seen). `ks-moonraker` maps the object to
`gcode_move.speed_factor`/`extrude_factor` (ratios).

**Intake.** `factors.set {speed?, flow?}` is checked as a whole (each
1..=1000 %, a number; at least one given) and written in every state,
latched and faulted included; no machine lock, no `Machine::state()`.
An applied change publishes with `refresh(false, ..)` before the answer
(`FactorsState`, the new values), so the `factors` object follows it. A
bad value or an empty call is `bad-request`, nothing changed.

**Console line and event.** One `console` entry per call, applied or
refused: `factors.set speed=90`, `factors.set speed=90 flow=105`, with the
error when refused. A change makes one `info` event: `factors.set by
client 3: speed 90 %, flow 100 %`; the same values again make the console
entry and no event. `M220`/`M221` lines make no event (they are lines of
their stream, as before).

**How far ahead.** "Moves already planned" is what the queue holds when
the value changes: the lookahead window (at least two moves, at most
about 2 s of motion), the pending moves and the committed ones. For long
slow moves that is several moves: in
`factors_set_during_a_console_batch_applies_to_later_moves` (36 mm at
10 mm/s) about seven moves, some 25 s, kept the old speed. The user
guide says so; K-820 tracks bounding the queue ahead by time.

**Tests.** `kiseki-gcode`: `factors::tests` (range, whole refusal,
sharing); `factors::a_change_applies_from_the_next_move_and_chord` (a
console arc of about a minute, the speed halved from another thread 20 s
in: the chords queued before keep 10 mm/s, later ones 5 mm/s, the next
G1 too, a later `M220 S100` overrides);
`factors::flow_applies_to_the_next_extruding_move`;
`factors::a_job_resets_the_factors_at_start_and_end` (done, failed and
cancelled ends, a console value not carried into the job, the file's
`M220` in force mid-job); `macros::a_macro_reads_the_factors_cell`.
`kiseki-printer` (`actions.rs`):
`factors_set_during_a_console_batch_applies_to_later_moves` (answered
within 250 ms while the batch runs; the batch ends far sooner than at
100 %; the batch's later `M220 S100` overrides),
`factors_during_a_job_and_their_lifetime` (100 % at the job's start after
a console setting, `factors.set` and an injected `M221` while printing,
100 % after the end); `intake_stays_free_during_a_homing` now sends
`factors.set` during the homing (answered within 200 ms);
`actions_make_console_lines_and_events` and `actions_refused_by_state`
cover `factors.set` (refusals, no event for the same value, applied while
latched).

**Not done.** The `motion` and `gcode_offset` objects and the state
document are unchanged (the state document has no `factors`). No CLI word
(K-684) and no web control (K-686).

## 16. As built: slice 4 (K-686)

Web only; nothing depends on hardware, so no hwtest.

`web/src/lib/control/FactorControls.svelte` (in the Heaters panel of
`#/control`, above the G-code offset row): two range sliders, Speed and
Flow, 10..300 % in steps of 5 (`controls.ts` `FACTOR_*`; the daemon takes
1..1000, a value set outside the slider's range by a line shows in the
number, and the slider is marked "outside 10..300, set by a line", also
in its `aria-valuetext`; nothing is sent unless the user moves it). A
slider sends `factors.set` on `change` (release) only; while dragging
nothing is sent and the number beside it stays the `factors` object's
value. The thumb ignores object updates while the user holds it (a local
value, set by `input`) and follows the object again once the request is
answered or the slider loses focus. A pointer release sends at once; a
keyboard change (an arrow press) sends 400 ms after the last one, so a
run of presses is one request, and a change made while a request is
pending is sent when it answers. The slider is never disabled for a
pending call (that would drop the keyboard focus); it is disabled when
`en.heat` is false and until the object has arrived. A refusal puts the
slider back to the value in force and shows the failure banner. The
explanation is a visible hint, not a `title`.
`ControlView.setFactors` sends one request per call; `factors` joins
`CONTROL_WANT`. The Z offset buttons are unchanged.

Tests: `FactorControls.test.ts` (values from the object and a delta; no
request while dragging, one on release with the last value; a delta
mid-drag leaves the thumb; a run of arrow presses sends once and keeps the
input enabled, a press while pending is sent after the answer; a value
outside the range is marked and sends nothing; `aria-valuetext`; refusal
resets the slider; disabled), `view.test.ts` (`setFactors`, no request
for an empty or non-numeric value).

**The fan slider (K-821).** The release rule above lives in
`web/src/lib/control/ReleaseSlider.svelte` (value in force, range, a
`send` that answers null on a refusal); the speed and flow sliders and
the control page's fan sliders use it. The fan cell is
`web/src/lib/control/FanSlider.svelte`: a fan set by its config rule
(`with-motors`, `cool`) shows the rule and has no slider, as before;
another fan gets 0..100 % in steps of 5, the thumb at the duty it runs
at (while `forced`, the held duty), `fan.set` on release, and now an
`aria-valuetext` of the percent. Before, a duty delta arriving mid-drag
moved the thumb, and each arrow press sent a request. Tests:
`FanSlider.svelte.test.ts` (the duty and a delta; no request while
dragging, one on release; a delta mid-drag leaves the thumb; a run of
arrow presses sends once, a press while pending is sent after the
answer; refusal resets the slider; a held fan; a rule fan has no
slider; disabled).

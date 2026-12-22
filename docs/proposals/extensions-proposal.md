# Extensions and extended G-code macros: proposal

Status: **PROPOSED** (2026-12-03, bean ksk-u9b3; section 4 brought in
line with the user's macro decisions of the same day). Slice 1 (section
4), slice 2 (sessions, the host protocol) and the hosts of `exec=` are built: see "As built" at
the end; the rest is not. The
user decisions of 2026-12-03 (rows under "Extensions and plugins" in
[decisions.md](../decisions.md)) are the frame; everything else is PROPOSED
or OPEN as marked, and section 12 lists what needs the user.

Sources: the daemon's code and docs, [config.md](../config.md) "Macros",
[host-architecture.md](../host-architecture.md) "Print-time queue", and the
code: `crates/kiseki-printer/src/core.rs` (intake, command thread,
`console_route`, `console_batch`), `crates/kiseki-machine/src/queue.rs`
and `machine.rs` (`queue_move`, `wait_idle`), `crates/kiseki-time`
(the world's run token), `crates/kiseki-gcode` (`Interpreter`,
`UnknownPolicy`, `Job`). Section 11 lists where this disagrees with
older text.

## 1. What it is and is not

**Is:**

- An **extension host**: a Python process the daemon starts, supervises
  and talks to over one socket with the daemon's own JSON envelope. One
  host runs many extensions; a config may declare several hosts.
- A **`printer` object** for async Python: dispatch machine work, await
  what you choose, run waits in parallel, read live state.
- A **dispatch table** in front of the G-code interpreter: built-in
  commands, macros and extension commands look the same to a console
  line, a G-code file and the API.
- **Extended G-code macros** (section 4): `gcode-macro` nodes in the printer
  config whose body is G-code with parameters, `{}` expressions over live
  printer state, and control lines (`IF`, `WHILE`, `LET`), evaluated line
  by line. No Python needed.
- A **lockstep mode** that keeps an extension host deterministic in a
  virtual-time world, so extensions are tested end to end like the rest.

**Is not:** per-move hooks (section 9); in-process Python (not ruled out,
not depended on: section 5.6); a way into print time (scripts run in
command time only); a safety mechanism (the emergency stop, device
host-loss timeouts and device thermal limits stay outside all of this);
the generic object model (the `ext` map is where it would grow);
authentication (section 5.7); a second scripting engine: an embedded
small Python was considered and dropped because it has no standard
library, so `math` and the rest would be ours to maintain (user,
2026-12-03).

## 2. The central semantic: what an await waits for

### 2.1 What the code does today

| path | returns when | lookahead across calls |
|---|---|---|
| `gcode.run` (one console line) | its motion has finished (`kiseki-api` doc on `GcodeRun`) | no: each line ends at rest |
| `gcode.batch` (lines as one queued command) | all lines ran | yes, one continuous run |
| `job.start` | the job's final state | yes |
| `Machine::queue_move` | the move is in `pending`; blocks while `pending` is full | yes: the motion thread plans the window |
| `Machine::wait_idle` | everything queued has run, toolhead at rest | flush point |

So a Python loop of `gcode.run` calls would stop at every move. The
daemon has no "accepted, keep going" answer today; this proposal adds it.

### 2.2 PROPOSED: awaiting a machine call means "accepted into the queue"

- A machine-changing call (`move`, `extrude`, `gcode`, `set_pressure_advance`
  ...) resolves when the command thread has handed it to the machine:
  for a move, when `queue_move` returned. `queue_move` blocks while the
  `pending` queue is full (`QueueOptions::pending`), so the await is the
  backpressure. A loop of awaited moves therefore stays one continuous
  lookahead run, exactly like `gcode.batch`.
- Completion is a separate, explicit await:
  - `await printer.idle()` = `wait_idle` (M400);
  - a call can return a **handle** (`h = await printer.move(...)`;
    `await h.done()`) for "this move has run". Done is derived from the
    motion thread's committed progress (print time of the move's end
    against the device clock model); it needs a small machine addition
    (a sequence number per queued item and a "completed up to" counter
    published by the motion thread). PROPOSED for slice 4; slices 2 and 3 have
    only `idle()`.
- Calls that are flush points in the machine (`home`, `probe`, `z_tilt`,
  `bed_mesh_calibrate`, today's `SET_INPUT_SHAPER`) wait for the queue to
  drain before they act; their await resolves when they have finished,
  because the machine call returns only then. This is stated per method.
- **State reads have two views** (config.md, "G-code
  behaviour", decided 2026-11-25): `printer.queued.position`
  (`Machine::queued_pose`: where the queue ends) and `printer.toolhead.live_position`
  (`Machine::position`: where the toolhead is). Temperatures and sensor
  values exist only "now".

### 2.3 Where calls run: the session

Every machine-changing call runs on the daemon's one command thread
(daemon decision: one serialised command queue; `queue_move` assumes one
command thread). A script gets the command thread through a **session**:

- a queued command like `gcode.batch`, but open-ended: it occupies the
  command thread from its first call until the script's command returns
  (or the session is closed), and takes the script's calls from a
  per-session inbox one at a time;
- a G-code dispatched to an extension (`PA_TOWER ...` typed in the
  console, a job line, `job.start {"run": ...}`) runs inside a session
  that the daemon opens for it; the Python handler receives it already
  open;
- a background task of an extension that wants the machine opens one
  explicitly: `async with printer.session() as p:` queues like any
  queued command (the queue's `busy`, state and allow-list rules apply).

Calls outside a session are reads, waits on state, and the immediate
methods (pause, cancel, estop, the allowed heater and fan changes). A
machine-changing call outside a session is refused `state` with a
message naming `printer.session()`.

The session uses the console's `Interpreter` for G-code (modal state is
shared, as two console lines share it today) or, inside a job, the job's
interpreter through the line injection path (`inject_console_line`).

### 2.4 Ordering guarantees (PROPOSED)

1. All calls of one session execute in the order the daemon received
   them. One host has one socket, so that is the order the host wrote
   them, which is the order the coroutines issued them.
2. A call issued after another call's await resolved executes after it.
3. Two concurrent coroutines of one command both moving: their calls
   interleave in issue order, decided by the event loop at await points.
   Legal, deterministic in lockstep, but rarely useful; the guide says
   "one task moves, others wait or read".
4. Two sessions never interleave: the second waits in the command queue
   until the first ends. Two extensions (or an extension and the console)
   cannot both move at once; that is the serialised queue doing its job.
5. Reads are answered from the published state document or, for the two
   position views, by a short read on the intake path; they are not
   ordered with queued calls except by rule 2. `printer.queued.position`
   read after an awaited move includes that move.
6. Waits on state (`heater.reached`, `wait_for`) run off the command
   thread (section 3.3) and never hold the queue.

### 2.5 A script that falls behind gets a planned stop

From `queue.rs` (module doc, "Invariant"): the lookahead window always
ends at rest, a committed prefix stays feasible when moves are appended,
and the last committed move of a run is committed only together with its
stop. A run starts streaming once its window holds the horizon, is full,
is flushed, or the input has been quiet for `gather` (20 ms). So when the
script is slow to send the next move, the motion thread keeps streaming
what is committed, which ends at rest: the toolhead decelerates to a stop
it had planned, and the next move starts a new run. No path lets a slow
producer starve a device mid-move. The cost is a visible pause (and an
ooze blob when extruding), never a hazard. The existing warning ("queued
motion fell to X ms, below the guarantee") is about the segment rate, not
about the producer, and is unaffected.

## 3. The `printer` object

### 3.1 One API

PROPOSED: the extension API **is** the daemon API (one envelope, one
method table in `kiseki-api`), plus an `ext.*` namespace that only an
extension-host connection may call. The Python `printer` object is a
typed client of it. Reasons: every new method is then usable by front
ends and the CLI too; the schema fixture check covers it; there is no
second layer to keep in step. The older "two declared layers" text
(since removed) is superseded by this; front-end-only commands
an extension declares are its own namespace (section 5.3).

New general methods (any client): `session.open`, `session.close`,
`session.call` (one machine call inside a session, answered when
accepted), `motion.position` (queued and now views), `wait.*`
(server-side waits on state, section 3.3), `heater.set_target` and
`fan.set` (immediate, typed). New host-only methods:
`ext.hello`, `ext.register`, `ext.command.add`, `ext.state.set`,
`ext.log`, `ext.progress`, `ext.yield` (section 6).

### 3.2 First Python-slice methods

| Python | wire | exists today |
|---|---|---|
| `await p.gcode("G1 X10 F600")` | `session.call {gcode}` (accepted) | line parsing and `Interpreter` yes; "accepted" answer no |
| `await p.move(x=, y=, z=, e=, feed=)` | `session.call {move}` -> `queue_move` | `queue_move` yes; wire no |
| `await p.set_pressure_advance(advance, smooth_time=None)` | `session.call {pa}` | `set_pressure_advance` yes (waits for the queue to drain until ksk-9ubx lands) |
| `await p.idle()` | `session.call {idle}` -> `wait_idle` | yes |
| `await p.home(*axes)` | `session.call {home}` | `machine.home` yes (queued, separate command) |
| `p.toolhead.position`, `p.toolhead.live_position` | `motion.position` | `queued_pose`, `position` yes; wire no |
| `p.state` (last state document), `await p.state_changed()` | `subscribe state` | yes (the `state` topic is retired: use `objects.subscribe` or `state.get`, api-object-model-proposal.md section 9) |
| `await p.heaters["bed"].set_target(60)` | `heater.set_target` (immediate, refusal answered) | via G-code yes; typed method no |
| `p.heaters["bed"].target`, `.temp` | state document | yes |
| `await p.progress(fraction, text)` | `ext.progress` | no |
| `p.log.info(...)` | `ext.log` -> `event` topic | event log yes, from ext no |
| `printer.now()`, `asyncio.sleep` | daemon time (section 6) | no |

Slice 4 adds: `await p.heaters["bed"].reached(t, within=)`,
`await p.wait_for(predicate_on_state, timeout=)`, move handles, `ext.state`.

### 3.3 Waits that do not hold the queue

`wait.temperature {heater, min, max, timeout}` and `wait.state {path,
op, value}` are served by the intake thread from the published state:
the request is parked and answered on the publisher pass that satisfies
it (state rate 4 Hz plus on change; a wait is answered within 250 ms of
the condition, inside the 1 s bar). The command thread is free meanwhile,
so `home()` in one task and `reached(60)` in another overlap. A wait
outside a session is fine; it changes nothing.

### 3.4 Cancel, pause, resume

| event | reaches the script as | daemon side |
|---|---|---|
| cancel (`job.cancel` of an extension job, `machine.abort` during its session, `queue.clear` of its queued session, the console's cancel) | `asyncio.CancelledError` raised in the command's task at its current await (the host calls `task.cancel()`); `finally` and `async with` cleanup run; machine calls made during cleanup are refused (the session is closed) | session closed first: outstanding calls answered `cancelled`; `Machine::abort` ends the running machine call; queued motion ends as `stop_motion` does today |
| pause (`job.pause` while an extension command is the job or runs inside the job) | nothing: the next machine call's await simply does not resolve until resume | the session stops taking calls; the job runner's pause path (move to rest, park as today) runs at that point |
| resume | the pending await resolves | session takes calls again |
| emergency stop | the session is closed and every task of every session sees `CancelledError`; the extension's `on_estop` hook (optional) is told after the fact | `estop` is immediate and never passes through an extension |
| host stops answering | see 5.4 | |

A script that never awaits (a CPU loop) cannot be preempted inside the
host: it stalls every extension of that host. It cannot stall the
machine: its session takes no calls, so queued motion runs out to a
planned stop (2.5) and the queue sits idle. The host liveness check
(5.4) then kills and restarts the host. Pause and cancel still act on
the machine at once; only the Python cleanup waits for the kill.

### 3.5 An extension command as the job

PROPOSED: `job.start {"run": "PA_TOWER START=0 END=0.08"}` makes an
extension command (or a macro) **the job**, alongside `job.start
{"file": ...}`. It gets the job's whole contract: `printing`/`paused`
summary, `job.pause/resume/cancel`, progress (from `ext.progress`
instead of file bytes), the journal and `interrupted` after a restart,
and the console allow-list during it (heater, fan, flow factor, offset
lines run; moves and homing refused). Typed in the console instead, the
same command runs as a console command: no job, no progress bar,
cancellable with `machine.abort`. A G-code file line naming an
extension command runs inside the file's job session; its progress is
the file's.

## 4. Extended G-code macros

User direction (2026-12-03): plain macros are G-code with parameters,
`{}` expressions and control lines that look like part of the language;
anything beyond that is Python (section 5). Everything below is
PROPOSED unless marked.

### 4.1 Where macros are written

User decision (2026-12-03): macros are declared **in the printer config**
(KDL), not in separate macro files. A user who wants them apart keeps them
in a KDL file of their own and `include`s it, as for any other node.

```kdl
gcode-macro "PRINT_START" {
    description "Heat, home, mesh, prime"
    param "BED" type="number" default=60 min=0 max=120
    param "EXTRUDER" type="number" default=210 min=0 max=300
    param "MESH" type="bool" default=#true
    gcode """
        M140 S{BED}
        ...
        """
}
```

- `gcode-macro "NAME"`: the name in the extended-command form the parser
  already recognises (`command_name` in `kiseki-gcode`: upper-case
  letters, digits, `_`, not a `G`/`M`/`T` number).
- `description "..."`: one line for lists and help.
- `param "NAME" type="number|bool|string" [default=] [min=] [max=]
  [required=] [description=]`:
  parameter names upper case; `default` a literal of the type, or
  `"{expr}"` evaluated at the call (it may read `printer.` names, so it
  can depend on the machine); no default = required (`required=#true`
  states it; with a `default` it is a load error); `description` a hint
  for front ends. Parameters arrive
  as any extended command's: `PRINT_START BED=60 MESH=false`, keys in any
  case; a value may be quoted (`T="Hello World"`, escapes `\"` and
  `\\`), see "As built". Unknown keys, wrong types and out-of-range values refuse the call
  before any line runs.
- `gcode """..."""`: the body, extended G-code in a KDL multi-line
  string (a raw one, `#"""..."""#`, when the body has `\` or `"` that
  KDL would read as escapes); its common indentation is removed. Or
  `gcode file="macros/pa_tower.gcode"`: the body read from a file,
  relative to the config file that declares the macro.
- `restore-modes=#false` on the node: the macro does not restore the
  positioning and extrusion modes when it ends (4.7).
- `visible=#false` and `group="name"` on the node (user, 2026-12-03):
  hints for front ends that list macros (hide it; a label to group by).
  They change nothing about calling it. `macros.list` gives every macro
  with its description, parameters (type, default as written, min, max),
  `visible` and `group`.
- The node is `gcode-macro` (user, 2026-12-03, asked as "gcode_macro";
  hyphenated like every config node). One constant (`macros::NODE`).

An error in a body names the config file (or the body file) and the real
line in it, and the column.

### 4.2 Where `{}` and control lines are valid

| place | `{}` and control lines | why |
|---|---|---|
| macro bodies | yes | the only place they are defined |
| print files (job) | no: a line may *call* a macro | a streamed file cannot jump back for a loop without buffering it; today `{` in a file is either a parse error or literal text in `M117`/`M118`/ignored commands, and must stay so |
| `gcode.batch`, console lines | no: lines may call macros | a block construct on one console line is not usable; a console that wants `{}` can be added later without changing macro bodies |
| config conditionals | the expression language only (4.9) | |

So no existing file changes meaning: the macro lexer runs on macro bodies
only, and everything else goes through today's `strip`/`parse_line`
unchanged. A slicer's start G-code calls `PRINT_START BED=[...]` with the
slicer's own substitution, as it does for other firmwares.

**Lexing a body line**: left to right; `{` opens an expression that ends
at the next `}` outside a string literal (expressions do not nest
braces; string literals in them may hold braces); `{{` and `}}` are
literal braces and a lone `}` is an error (amended 2026-12-04, see "Brace
escapes" in the as-built part); outside braces, `;` ends the line
and `(` ... `)` is a comment, as today. Inside braces `;`, `(`, `*` are
expression characters. Line numbers (`N`) and checksums (`*`) do not
exist in macro bodies.

### 4.3 Expressions

A small typed language of our own, parsed and type-checked when the
config loads.

| item | form |
|---|---|
| types | number (an exact decimal), bool, string |
| literals | `12`, `0.45`, `true`, `false`, `"text"`, constant `pi` |
| operators | `+ - * / %`, `== != < <= > >=`, `and or not`, `c ? a : b`, parentheses |
| functions | `min max abs round(x[, digits]) floor ceil sqrt` |
| names | the macro's parameters (upper case, as declared), its locals (lower case by convention), and `printer.` (4.4) |

No implicit conversions: `1 and true` is a type error, a string compares
only to a string.

**Numbers are exact decimals** (user, 2026-12-03: exact comparison keeps
the language simple and unsurprising): a decimal mantissa and scale,
about 28 significant digits. A literal such as `0.2` is held exactly;
`+ - *` of exact values are exact (`0.2` added 200 times `== 40`), and a
result that needs more digits than the type holds is a run-time error,
never a silent rounding. `/`, `%` and `sqrt` are exact when the true
result fits the type (decided with exact integer arithmetic on mantissa
and scale, never by a rounded round trip); otherwise they, and `pi`,
round to the type's precision, and their results, and what is computed
from them, are marked inexact and round again rather than fail
(`pi * d * d`, `sqrt(2) * 3.7`). Comparison looks at the value only. Overflow (about
7.9e28) is a run-time error. A machine value (an f64: positions,
temperatures) becomes the shortest decimal that round-trips to it. A
number substituted into a command line is its decimal text, trailing
zeros trimmed, never an exponent (`0.0425`, `40`): an exact value in
full, an inexact one with at most 17 significant digits (enough for the
f64 the G-code parser reads); the parser reads that line as it reads
any. A bool is written `true`/`false` (never `1`/`0`, so a number
and a bool are never confused; user, 2026-12-03); a string as is. No
string functions in this slice (wanted later).

Load errors (file, line, column): syntax, unknown name, unknown heater
or fan, wrong type, a condition that is not bool, a call to an unknown
command, recursion, an unbalanced block, and a local read where it is
not definitely set (a forward pass over the control flow: a local set
only in an `IF` branch or a `WHILE` body is not set after it). Run errors (4.8): division by
zero, a non-finite result, a value that is absent (a heater with no
reading).

### 4.4 Printer state names

> The names as built differ from this table, and
> [api-object-model-proposal.md](api-object-model-proposal.md) section 7
> (accepted 2026-12-06) reconciles them with the API's objects: a name
> `printer.<id>.<field>` is that object's field, with the same data.

One root, `printer.`; parameters and locals can then never collide with
state. The values are read **when the expression is evaluated**, on the
thread running the macro, from the machine and the loaded config (not
from the published state document, which lags up to 250 ms and lacks the
queued pose). The names follow the state document's field names where
one exists.

As built (OM0 of `api-object-model-proposal.md`, section 7.2): the
names below are the object model's paths; the table lists them so.

| name | type | source | view |
|---|---|---|---|
| `printer.toolhead.position.x` `.y` `.z` `.e` | number | `Machine::queued_pose`, in G-code coordinates | queued: where the queue ends |
| `printer.toolhead.live_position.x` `.y` `.z` | number | `Machine::position` (doc `machine.position`) | live; after motion only meaningful behind `M400` |
| `printer.toolhead.homed.x` `.y` `.z` | bool | doc `machine.homed` | live |
| `printer.machine.state` | string | doc `machine.state` | live |
| `printer.heaters.<name>.temp` `.target` | number | doc `heaters[]` (`temp` may be absent) | live |
| `printer.fans.<name>.duty` | number | doc `fans[]` | live |
| `printer.sensors.<name>.temp` | number | doc `sensors[]` | live |
| `printer.job.state` | string | the job's state (`running`, `paused`, ...); `none` outside | live |
| `printer.job.objects.count` | number | labelled objects in the job's file (0 outside a job or without labels) | file, read ahead |
| `printer.job.objects.all.<x/y/z>.<min/max/center>` | number | bounds over all labelled objects: X/Y from the labels' outlines and centres only, Z from the extruding moves inside each object's START/END markers | file, read ahead |
| `printer.job.objects.<index>.<x/y/z>.<min/max/center>` | number | one object's bounds, in file order | file, read ahead |
| `printer.gcode_offset.x` `.y` `.z` | number | doc `gcode_offset` | live |
| `printer.config.axes.<x/y/z>.min` `.max` | number | loaded config | fixed |
| `printer.toolhead.filament_diameter` `.nozzle_diameter` | number | loaded config (the active toolhead's extruder) | live |

"Live" values reflect what has *executed*: a heater target set by an
`M104` queued behind motion is seen once the motion before it has run
(`M400` first when it matters). Names of heaters, fans and sensors are
checked against the config at load; a name that is not an identifier is
written `printer.heaters["hotend-2"]`. Later, not in the first slice:
`printer.ext.<extension>.<key>` (JSON, so typed at run time),
`printer.mesh.active`, `printer.job.layer`.

### 4.5 Control lines and variables

| line | does |
|---|---|
| `IF {cond}` / `ELSEIF {cond}` / `ELSE` / `END` | conditional |
| `WHILE {cond}` / `END` | loop; the condition is evaluated before every pass |
| `LET name={expr}` | create or change a local, written as a G-code parameter: no spaces around `=` (`LET n={n + 1}`; `LET n = {...}` is a load error that says so); the value is a literal (`1`, `true`), one `{expression}`, or a quoted string template (`"text {x}"`, as built); several in one line (`LET a=1 b={a + 1}`) are set left to right; scope is one invocation of the macro; the type is fixed by the first `LET` (checked at load) |
| `ECHO text {expr}` | a message to the caller's console output (and the job's output) |
| `PROGRESS {fraction} text` | the job's progress when the macro is the job (3.5); otherwise ignored |
| `ABORT text {expr}` | stop the macro and its caller with this message |

One block terminator, `END`, closes `IF` and `WHILE` (user, 2026-12-03).
An unbalanced block is a load error naming the `IF` or `WHILE` left
open, or the stray `END`. There is no `FOR` (user, 2026-12-03): a counted
loop is a `WHILE` over a local the body increments. Control words are
reserved command names. Indentation is free.

**Bounds.** One run of a macro may make 100 000 `WHILE` passes in all
(every loop of every level, called macros included); the pass past that
is a run error naming the macro and the `WHILE` line. A tower of a few
thousand layers stays far below; nested loops share the budget, so an
empty spin of any nesting ends within a fraction of a second. Cancel,
pause, abort and a machine fault are checked before **every** step,
control lines included, so a loop that moves nothing still reaches them;
that holds for a console macro typed during a job too (it runs on the
job's thread: the job's cancel ends it). Calling another macro is a command
line; the command word must be literal (never `{}`), so the call graph is
known at load, recursion is a load error, and depth is capped at 8.

**Decimal steps.** Because numbers are exact decimals, `LET
pa={pa + 0.005}` with `WHILE {pa <= 0.08}` runs exactly the 17 passes a
reader counts.

### 4.6 The line that is not crossed

A macro has parameters, locals of three scalar types, conditionals,
loops, messages and failure. It has **no** user functions, no lists or
maps, no string processing beyond `{}` formatting, no parallel waits, no
files, no sensor streams, no results written back to config. A request
for any of those is answered with Python (section 5), not with a new
macro feature. This is the rule for refusing later additions.

### 4.7 Evaluation and the motion queue

A macro is compiled at load into a list of steps (command template,
jump, `LET`, ...) with file and line. Invoking it runs those steps **on
the caller's thread through the caller's `Interpreter`**: the command
thread for a console line, the job runner for a file line or a job. For
each command line: evaluate its `{}` now, against live state, parse the
resulting text with today's `parse_line`, execute it through the
dispatch table (4.8), then go on. Nothing is rendered up front.

Continuous lookahead follows from the existing path, with no new
mechanism: `G1` reaches `Machine::queue_move`, which returns as soon as
the move is in `pending` and blocks only while `pending` is full. A loop
of `G1` lines therefore feeds the queue exactly as the job runner feeds
it from a file: the macro stays ahead of the toolhead, and the run stays
one lookahead run until a flush point (`M400`, `G28`, today's
`SET_PRESSURE_ADVANCE` until ksk-9ubx) or a pause longer than `gather`.
Evaluating a line costs microseconds; the planner, not the macro, sets
the pace.

Consequences:

- **No session is needed for macros.** Sessions (2.3) exist to give an
  out-of-process script the command thread; a macro already runs on it.
  Sessions move to the first Python slice.
- `printer.toolhead.position.*` after a `G1` includes that `G1` (queued view).
  A `printer.toolhead.live_position.*` read that should see the move done needs `M400`
  first, as config.md says; the macro language does not insert it.
- **Modal state** (ASSUMED, coordinator's working assumption, not yet
  confirmed by the user): when a macro ends, normally, by `ABORT` or by
  a failed line, the positioning and extrusion modes (`G90`/`G91`,
  `M82`/`M83`) are set back to what they were when it started; each
  nested macro restores its own. A macro meant to set a mode says
  `restore-modes=#false` on its node. `G92`, the feed rate and the
  factors are the caller's as in a file. The default is one constant
  (`RESTORE_MODES_DEFAULT` in `kiseki-config`).

**Pause and cancel.** In a job, the runner checks pause and cancel
between file lines (`Runner::main`); a macro called from a job gets that
check as a hook and calls it before each of its own lines, so pausing in
the middle of a 200-layer tower pauses at the next line, not after the
macro. On the console, `machine.abort` ends the running machine call and
the macro sees the abort before its next line.

### 4.8 One dispatch table; errors

In front of `Interpreter::execute`, on the command thread and in the job
runner: `NAME -> Builtin | Macro(id) | Extension{ext, command}`, looked up
before the `UnknownPolicy`.

| collision | result |
|---|---|
| macro or extension command named like a built-in | refused: load error for a macro, `ext.command.add` refused for an extension |
| two macros with one name | load error naming both files |
| macro and extension command with one name | the macro wins (config is loaded first); `ext.command.add` refused with the macro's file |
| control word (`IF`, `LET`, ...) as a macro name | load error |

A missing extension (host down) is a failed command ("extension X is not
running").

**What the user sees.**

- Load errors are config errors: they appear in `config.errors` and in
  `ks-printer check`, as `printer.kdl:214:22: error: macro PA_TOWER: unknown name
  printer.heaters.hotend (heaters: extruder, bed)`. The config does not
  load, as for any other config error (strict config).
- Run errors and failed commands end the macro and fail its caller like
  any failed line: `PA_TOWER (printer.kdl:231): SET_PRESSURE_ADVANCE
  ADVANCE=0.0425: (the reason)`, one `called from` line per macro level.
  In a job, the job ends `Failed` by today's path; motion already queued
  runs out to its planned stop (2.5). Nothing a macro does is a machine
  fault by itself.

### 4.9 Config conditionals

The same expression language serves config.md's open conditional
sections: same syntax, same type checker, with only config-defined
values in scope (no `printer.` live state), evaluated once at load.
Designed when conditionals are built, not in these slices.

### 4.10 OPEN in the macro design

- The modal-state rule of 4.7 is assumed, not confirmed.
- Whether `{}` is wanted on console lines later (single-line only).

## 5. The extension host

### 5.1 Declaring extensions

```kdl
extensions {
    python "/usr/bin/python3"        // default: python3 on PATH; 3.11 or later
    host "main" {
        path "~/kiseki-ext"          // added to sys.path
        extension "pa_tower" module="kiseki_ext.pa_tower"
        extension "print_start" file="print_start.py" {
            option "park_z" 5        // passed to the extension as a dict
        }
    }
    host "heavy" {
        extension "resonance" module="kiseki_ext.resonance"
    }
}
```

A host with no `host` block: none run; the daemon is Python-free as
today. Extension names are unique across hosts; they key commands,
state, logs and faults.

### 5.2 Lifecycle

| step | what |
|---|---|
| start | after the config loads, before bring-up; the daemon makes a `socketpair` and runs `python -I -m kiseki_ext.host --fd N --host main` (environment: the daemon's, minus nothing; `PYTHONPATH` from `path`) |
| hello | the host sends `ext.hello {host, python version, package version}`, then for each extension imports it and sends `ext.register {name}` and its `ext.command.add` calls; an import or setup error fails that extension only (logged, shown in state) |
| ready | the extension's commands enter the dispatch table; state shows it `ready` |
| crash (process exits) | its sessions are closed (outstanding calls `cancelled`); see 5.4; restart with backoff 1, 2, 4 ... 30 s; after 5 crashes in 10 min the host stays `failed` until `ext.restart` or a config reload |
| config reload | hosts whose block changed are stopped (SIGTERM, 2 s, SIGKILL) and started again; unchanged hosts keep running |
| daemon exit | SIGTERM to every host after the job is cancelled, as the signal rule says |

State document (new, PROPOSED): `ext.hosts[name] = {state: starting |
ready | restarting | failed, pid, restarts, last_error}` and
`ext.extensions[name] = {host, state, commands, published: {...}}`.
Events: host start, crash with exit status and the last stderr lines
(stderr is captured into the daemon log line by line, tagged with the
host), extension failure with the Python traceback.

### 5.3 Protocol additions

All in the existing envelope; every host-to-daemon request carries
`"ext": "<name>"` (or none for host-level calls), so identity is the
extension, not the connection (user decision 2).

| method | does |
|---|---|
| `ext.register {name}` | declares an extension of this host |
| `ext.command.add {name, help, params}` | adds a G-code command to the dispatch table; `params` is a typed list (as macro `param`s) so the daemon checks `KEY=VALUE` before calling Python and front ends can show a form |
| `ext.state.set {key, value}` | publishes JSON under `ext.extensions[name].published` (bounded: 16 KiB per extension) |
| `ext.progress {fraction, text}` | progress of the command it is serving (job progress if it is the job) |
| `ext.log {level, message}` | an `event` with the extension's name |
| `ext.method.add {verb, class}` | API namespace registration: `<name>.<verb>` becomes callable by any client, class `read` or `queued` (queued: runs in a session the daemon opens); immediate methods are not offered to extensions. Slice 5 |
| `ext.overlay.write {path, value}` | writes a calibration result to the extension's own overlay file, recorded with its base value (config.md "Not built"); refused for keys outside the extension's declared section. Slice 5, with the overlay design |
| `ext.yield {waiting}` | lockstep marker (section 6) |

Daemon to host: responses, `ext.invoke {ext, command, params, session}`
(run a G-code command), `ext.cancel {session}`, `ext.pause`/`ext.resume`
(informational), `ext.tick {now}` (timer wake, section 6), and the
subscribed topics.

The dispatch table and its collision rules are in 4.8; an extension
command is its `Extension` entry, added by `ext.command.add`.

### 5.4 Host failure and hangs

**Liveness:** the host yields (`ext.yield`) whenever its event loop has
nothing ready; it is "computing" between a daemon message and its yield.
Computing longer than `extensions.hang-timeout` (PROPOSED 10 s real
time) with a session open, or 60 s without, is a hang: the daemon closes
its sessions, kills it (SIGKILL) and restarts it by the crash policy.

| running when the host dies or hangs | result |
|---|---|
| a file print, no extension command active | nothing; the print goes on. A later line naming one of its commands fails the job |
| an extension command inside a file print | the line fails, so the job ends `Failed` (as any failed line: today's job failure path, heaters as that path leaves them); motion already queued runs out to a planned stop |
| an extension command as the job | job `Failed` with "extension host X exited/hung"; same planned stop |
| an extension console command | the command fails with `io` (not a machine fault); planned stop |
| idle | restart only |

None of these is a machine fault: the machine stays `ready` (heaters,
homing kept). Extension failure is a command failure. If the user wants
"host died = halt", that is decision 6.

### 5.5 The Python side

Package `kiseki_ext` (pure Python, stdlib only, in `python/` of this
repo; installed by `pip install` from the repo or found via
`PYTHONPATH` set by the daemon to its own copy):

| module | contents |
|---|---|
| `host` | entry point: socket from `--fd`, the loop, import and register extensions, route `invoke`/`cancel` |
| `loop` | the event loop (below) |
| `printer` | the `Printer` and `Session` objects, typed results, errors (`Refused`, `Faulted`, `Cancelled` = `asyncio.CancelledError`) |
| `wire` | envelope, request ids, futures per id |
| `testing` | a fake daemon for extension unit tests |

An extension module:

```python
from kiseki_ext import extension, command, Number

ext = extension("pa_tower")

@ext.command("PA_TOWER", help="...", params={"START": Number(0), ...})
async def pa_tower(p, START, END, ...):
    ...
```

**Event loop: stock asyncio, time from the daemon.** A subclass of
`asyncio.SelectorEventLoop` whose `time()` returns daemon time and whose
selector's `select(timeout)` is where the loop would sleep: it sends
`ext.yield {until: now + timeout}` (or `until: null`) and blocks on the
socket. The daemon answers with messages or with `ext.tick {now}` when
`until` has come on its clock. Because timers are asyncio's own
(`call_at` against `time()`), `asyncio.sleep`, `wait_for`,
`asyncio.timeout`, `gather` and `TaskGroup` all work unchanged and run
on daemon time, which is virtual time in a simulated world.

**Blocking work** (numpy fits, file parsing): `await p.offload(fn,
*args)` runs `fn` in a worker process pool of the host
(`concurrent.futures.ProcessPoolExecutor`, size 1 by default) so other
extensions keep running. In lockstep (section 6) it runs inline (the
world is frozen anyway, results are identical). Code that blocks the loop
anyway is caught by the hang timeout; the loop logs any callback over
1 s with the extension's name (asyncio's slow-callback debug hook).

### 5.6 In-process later

Nothing here depends on a process boundary beyond the socket: an
in-process interpreter would be a participant thread speaking the same
messages over an in-memory channel (`DaemonHandle` is already the same
entry the intake uses), with the same lockstep markers. Nothing here
depends on in-process either.

### 5.7 Security

Hosts the daemon starts get one end of a `socketpair`: no address
exists to connect to, so no other process can pose as them. A host run
by hand for development connects to the daemon's Unix socket (mode 0600,
same user) and sends `ext.hello`; that is accepted only on the Unix
socket, never on the WebSocket or TCP, and only when the config names
that host with `external #true`. An extension runs as the daemon's user
with full Python: installing one is trusting it, as installing any
program. Tokens (daemon slice 4) do not change this.

## 6. Virtual time: lockstep

### 6.1 The problem

`kiseki-time` runs one participant at a time; virtual time jumps only
when every participant is blocked through the crate. A Python process is
invisible to it. If the bridge thread waited for the host through the
clock, virtual time would run on while Python computes and the result
would depend on real CPU speed. Today's external clients already have
this: a server thread is outside the world and its requests are picked
up by the intake's 10 ms poll "at whatever virtual instant the world
happens to be at" (`core.rs`, the comment by `INTAKE_POLL`). That is
fine for a human at a console, not for a test.

### 6.2 PROPOSED answer: the host computes in zero virtual time

The **bridge** for a host is a participant thread of the world (spawned
through the clock), not a server thread. Protocol rule: after every
batch of messages the daemon sends, the host runs its loop until nothing
is ready and then sends `ext.yield {until}`. In a virtual world the
bridge, after writing to the host, **reads the socket with a real
blocking read while holding the run token**, until the yield arrives.
Holding the token freezes the world, so whatever Python does takes zero
virtual time, and every request the host made is handed to the daemon at
one deterministic virtual instant. Then the bridge:

- puts the host's requests into the intake/session inboxes as a
  participant would (deterministic wake-ups, no poll);
- blocks through the clock until the next of: a response or topic
  message for the host, or `until` (a clock deadline); on `until` it
  sends `ext.tick {now}`.

This is exactly what an in-process participant computing for a while
looks like to the world, so the scheduler needs no new concept. Checked
against `kiseki-time`:

- liveness: the bridge blocks with a deadline when the host has timers,
  without one when it waits only on the daemon; a host waiting forever on
  a reply that never comes is then a correctly reported deadlock;
- the real-time **watchdog** (30 s holding the token) catches a hung
  Python in a test; the bridge sets its own read timeout (the hang
  timeout, 10 s) below it and fails the host first;
- clippy: the bridge's socket reads are real I/O, allowed on that module
  as on the server module.

On a real clock the same protocol runs without holding anything: the
bridge reads whenever data arrives; yields only feed the liveness check.

**Determinism holds if the Python side is deterministic:** one host
thread, our loop, time only from `loop.time()` / `printer.now()`,
`offload` inline, hash randomisation off (`PYTHONHASHSEED=0` set by the
daemon in virtual worlds), no wall-clock reads that steer logic. Two
hosts are deterministic too: each bridge is its own participant and the
scheduler orders them.

### 6.3 Tests

| layer | how | in CI |
|---|---|---|
| daemon side | a **Rust stand-in host** (`kiseki-printer` test support) speaking the same protocol over an in-memory duplex with the same yield rule; scripted extensions as Rust closures | every run (`test-quick`) |
| Python package | `unittest` against `kiseki_ext.testing` (fake daemon, no processes) | `python3 -m unittest` added to the checks |
| end to end | a real `python3` host started by the daemon in a virtual world running `pa_tower` against `SimPrinter`; the same seed twice gives the same event log and captured moves | a few tests; slow list if over 10 s |

CI needs Python 3.11 or later (`TaskGroup`, `asyncio.timeout`); the
machine here has 3.14. A test that finds no suitable Python is skipped
with a message, never silently passed (PROPOSED; OPEN whether CI must
fail instead).

## 7. Worked examples

### 7.1 Pressure-advance tower (ksk-3f6m): the first slice's goal

As an extended G-code macro in the printer config (as shipped in
`configs/printers/ender3-skr-mini-eddy.kdl`, defaults for a bowden
extruder):

```kdl
gcode-macro "PA_TOWER" group="calibration" {
    description "Pressure-advance tower: single-wall square, advance rises with Z"
    param "START" type="number" default=0 min=0 max=2
    param "END" type="number" default=1 min=0 max=2
    param "HEIGHT" type="number" default=40 min=2 max=200
    param "SIZE" type="number" default=40 min=10 max=150
    param "LAYER" type="number" default=0.2 min=0.05 max=0.6
    param "WIDTH" type="number" default=0.45 min=0.2 max=1.2
    param "FEED" type="number" default=40 min=5 max=300
    param "FIRST_FEED" type="number" default=20 min=5 max=300
    param "X" type="number" default="{(printer.config.axes.x.min + printer.config.axes.x.max) / 2}"
    param "Y" type="number" default="{(printer.config.axes.y.min + printer.config.axes.y.max) / 2}"
    gcode """
        LET h={SIZE / 2}
        IF {X - h < printer.config.axes.x.min or X + h > printer.config.axes.x.max or Y - h < printer.config.axes.y.min or Y + h > printer.config.axes.y.max}
          ABORT the {SIZE} mm tower at X{X} Y{Y} does not fit the bed
        END
        IF {HEIGHT > printer.config.axes.z.max - 1}
          ABORT a {HEIGHT} mm tower is taller than the Z travel
        END
        ; Whole layers; a whole-number counter (exact), the advance computed from it.
        LET layers={floor(HEIGHT / LAYER + 0.5)}
        LET d={printer.toolhead.filament_diameter}
        LET de={SIZE * WIDTH * LAYER / (pi * d * d / 4)}   ; filament per side, mm
        G90
        M83
        G1 Z{LAYER + 5} F600
        G1 X{X - h} Y{Y - h} F3000
        G1 Z{LAYER} F300
        LET n=0
        WHILE {n < layers}
          LET pa={START + (END - START) * n / max(layers - 1, 1)}
          LET f={(n == 0 ? FIRST_FEED : FEED) * 60}
          SET_PRESSURE_ADVANCE ADVANCE={pa}
          G1 Z{LAYER * (n + 1)} F300
          G1 X{X + h} Y{Y - h} E{de} F{f}
          G1 X{X + h} Y{Y + h} E{de}
          G1 X{X - h} Y{Y + h} E{de}
          G1 X{X - h} Y{Y - h} E{de}
          PROGRESS {(n + 1) / layers} layer {n + 1}/{layers}, PA {round(pa, 4)}
          LET n={n + 1}
        END
        G1 Z{min(LAYER * layers + 10, printer.config.axes.z.max)} F300
        M400
        ECHO PA tower done: {layers} layers, PA {START} at Z{LAYER} to {END} at Z{LAYER * layers}
        """
}
```

Run from the console (`PA_TOWER START=0 END=0.06`), from a file line, or
as the job (`job.start {"run": "PA_TOWER START=0 END=0.06"}`, 3.5).
Heating and homing are the user's (or `PRINT_START`'s) before it. The
loop counts layers with a whole-number local and computes the advance
from it, so the last layer gets exactly `END`.

The same in Python, for comparison:

```python
# kiseki_ext/pa_tower.py
from kiseki_ext import extension, Number

ext = extension("pa_tower")

@ext.command("PA_TOWER", help="Square tower; pressure advance rises with Z",
             params={"START": Number(0.0), "END": Number(0.08),
                     "HEIGHT": Number(40.0), "SIZE": Number(40.0),
                     "LAYER": Number(0.2), "WIDTH": Number(0.45),
                     "FEED": Number(100.0), "X": Number(None), "Y": Number(None)})
async def pa_tower(p, START, END, HEIGHT, SIZE, LAYER, WIDTH, FEED, X, Y):
    lim = p.config.axes
    cx = X if X is not None else (lim.x.min + lim.x.max) / 2
    cy = Y if Y is not None else (lim.y.min + lim.y.max) / 2
    d = p.toolhead.filament_diameter
    area = WIDTH * LAYER / (math.pi * d * d / 4)   # filament mm per mm of path
    corners = [(cx - SIZE/2, cy - SIZE/2), (cx + SIZE/2, cy - SIZE/2),
               (cx + SIZE/2, cy + SIZE/2), (cx - SIZE/2, cy + SIZE/2)]
    layers = int(HEIGHT / LAYER)
    await p.gcode("G90")
    await p.move(z=LAYER, feed=10)
    await p.move(x=corners[0][0], y=corners[0][1], feed=150)
    e = p.queued.position.e
    for n in range(layers):
        pa = START + (END - START) * n / max(layers - 1, 1)
        await p.set_pressure_advance(pa)
        await p.move(z=LAYER * (n + 1), feed=10)
        for (x0, y0), (x1, y1) in zip(corners, corners[1:] + corners[:1]):
            e += area * math.hypot(x1 - x0, y1 - y0)
            await p.move(x=x1, y=y1, e=e, feed=FEED)   # accepted, not finished
        await p.progress((n + 1) / layers, f"layer {n+1}/{layers}, PA {pa:.4f}")
    await p.idle()
    p.log.info(f"PA tower done: {START} to {END} over {HEIGHT} mm")
```

**Which reads better:** for this tower, the macro, slightly: it reads
like the G-code it produces and a user can check each line against what
the printer does. Python wins as soon as the path is data (the corner
list, a non-square pattern, several towers), and it is the only option
for anything past 4.6.

**What it exposed:** (a) config facts (axis limits, filament diameter)
are needed, and they are not in the state document: hence
`printer.config.*` (and `p.config` in Python); (b) a default that
depends on the machine (the bed centre) needs expression defaults;
(c) progress must come from the macro when it is the job: hence
`PROGRESS`; (d) `M83` would leak into the caller: hence the modal-state
rule (4.7); (e) since ksk-9ubx `SET_PRESSURE_ADVANCE` changes inside a
run once advance is on, so the tower is one run after its first change
from off; (f) nothing needed a session or "accepted" semantics: `G1`
lines from the loop take the same path as file lines (4.7).

### 7.2 PRINT_START

```kdl
gcode-macro "PRINT_START" {
    description "Heat, home, mesh, prime"
    param "BED" type="number" default=60 min=0 max=120
    param "EXTRUDER" type="number" default=210 min=0 max=300
    param "MESH" type="bool" default=#true
    gcode """
        M140 S{BED}
        M104 S150                             ; soften, do not ooze
        IF {not (printer.toolhead.homed.x and printer.toolhead.homed.y and printer.toolhead.homed.z)}
          G28                                 ; the bed heats meanwhile
        END
        M190 S{BED}
        IF {MESH}
          BED_MESH_CALIBRATE
        ELSE
          ECHO skipping the mesh
        END
        G1 Z5 F600
        M109 S{EXTRUDER}
        IF {printer.heaters.hotend.temp < EXTRUDER - 5}
          ABORT hotend at {printer.heaters.hotend.temp}, wanted {EXTRUDER}
        END
        """
}
```

Python, with heating and homing overlapped explicitly:

```python
ext = extension("print_start")

@ext.command("PRINT_START", params={"BED": Number(60), "EXTRUDER": Number(210),
                                    "MESH": Bool(True)})
async def print_start(p, BED, EXTRUDER, MESH):
    await p.heaters["bed"].set_target(BED)
    await p.heaters["extruder"].set_target(150)   # soften, do not ooze
    if not all(p.state.homed.values()):
        await p.home()                            # bed heats meanwhile
    async with asyncio.timeout(600):
        await p.heaters["bed"].reached(BED - 1)   # off the command thread
    if MESH:
        await p.gcode("BED_MESH_CALIBRATE")
    await p.move(z=5, feed=10)
    await p.heaters["extruder"].set_target(EXTRUDER)
    await p.heaters["extruder"].reached(EXTRUDER - 2, within=3)
```

**Which reads better:** the macro, clearly; it is what users already
write. Python is worth it only for what the macro cannot say: a timeout
on the heat-up, a settle band (`within=3`), two waits in parallel.

**What it exposed:** (a) the macro's `printer.heaters.hotend.temp` read
after `M109` is a live read and needs no `M400` (temperatures have only
the live view); (b) a heater target set from Python must be an awaited
call that can be refused (an out-of-range target, a faulted heater), not
an attribute assignment that has nowhere to report: `set_target`, an
immediate method like the console's allowed heater lines; (c)
temperature waits must not hold the command thread (3.3), else `home()`
and `reached()` cannot overlap; (d) `asyncio.timeout` must run on daemon
time (5.5); (e) the macro overlaps heating and homing only by ordering
(`M140`, `G28`, `M190`), which is enough for the simple case and shows
where the line is.

### 7.3 Resonance measurement (ksk-2xzs), on paper

A script drives a sweep (`move` calls, accepted semantics) and needs the
accelerometer samples, time-aligned with the moves, afterwards.

Needed: (1) a **sample stream** method, `stream.open {sensor, rate}` ->
samples delivered to the host in batches with device timestamps mapped
to host print time (the clock model exists in `kiseki-host`); on the
wire, binary frames or base64 batches, unmeasured; through the bridge,
not the 4 Hz state document; (2) the print time of moves (move handles
with start and end print times, 2.2) to cut the stream; (3) `offload`
for the FFT; (4) `ext.overlay.write` for the shaper result.

**What it exposed:** the state-document path is far too slow for
sensors; a stream path per extension is needed, bounded and droppable
like the tap's queues; and move handles must carry print time, not only
"done". None of it is in the first slices; nothing in the design blocks
it (the bridge already carries topics per host).

## 8. Costs

| item | number |
|---|---|
| RAM, one host | CPython with asyncio about 15 to 25 MB RSS (unmeasured on the target SBCs); each extension adds its imports; numpy about 30 MB more |
| RAM, daemon | per host: bridge thread, buffers; per session: an inbox of 64 calls (unmeasured, small) |
| wire | one JSON request and response per move, about 150 B each over a socketpair; at 500 moves/s (dense G-code from Python) about 150 kB/s, well within a local socket (unmeasured) |
| CPU | Python per move: building and parsing a JSON message, order 20 to 50 us on an SBC core (unmeasured). Dense infill from Python is not the target; a file job is |
| macros | compiled steps held in memory, a few KB per macro (unmeasured); evaluating one line's expressions is microseconds against a planner that runs at most a few thousand moves/s (unmeasured) |
| flash | none: firmware is untouched |
| latency | one round trip per awaited call; the pending queue hides it while it is not empty |

## 9. Per-move hooks later

A hook that sees or alters every move would sit upstream of the planner,
in command time, between the interpreter's move and `queue_move`. It
cannot be one round trip per move. It could be added as a **batched
filter**: the daemon hands the host a block of moves (say 256) and takes
the block back, with the pending queue sized so a batch in flight never
starves the window; the transport could be a shared-memory ring beside
the socket, with the same lockstep marker per batch. Nothing here closes
that door: the bridge is per host, sessions already sit on the command
thread where such a filter would run, and the wire schema leaves room
for a binary side channel.

## 10. Build plan

Sizes: rough lines of Rust (or Python) including tests.

| slice | bean | content | touches | size |
|---|---|---|---|---|
| **1. Dispatch table and extended G-code macros** | ksk-iimw | `gcode-macro` config nodes and the body lexer (4.1, 4.2), expression parser, type checker and evaluator with file/line/column errors, `printer.*` names (4.4), control lines and bounds (4.5), compiled steps run through the caller's `Interpreter`, pause/cancel hook from the job runner, dispatch table (`Builtin`, `Macro`), `job.start {run}` with `PROGRESS`, the modal-state rule, `PA_TOWER` shipped in the Ender config; virtual-time tests: the tower under the daemon on the simulator is one lookahead run per layer, cancel and pause mid-loop, `WHILE` cap, load errors with positions, no change to any existing test G-code file; user guide page | `kiseki-gcode` new `macros` module (1400), `kiseki-config` (200), `kiseki-printer` (300), `kiseki-api` (50), docs | about 2000 |
| **2. Sessions and the host protocol, Rust stand-in** | ksk-zxkq | `session.open/close/call` with accepted semantics (`gcode`, `move`, `pa`, `idle`, `home`), `motion.position`, `heater.set_target`; dispatch `Extension` entries; bridge thread with lockstep; `ext.hello/register/command.add/yield/log`; Rust stand-in host; tests: a loop of 200 moves is one run, falling behind gives a planned stop, cancel mid-loop, estop, hung host, same seed same log | `kiseki-api` (400), `kiseki-printer` (1400), `kiseki-gcode` (50) | about 1850 |
| **3. Python host** | ksk-rxbo | `kiseki_ext` package (host, loop, printer, wire, testing); `extensions` config block; process start, stderr capture, restart policy, `ext` state; `ext.progress`, `p.config`; the Python `PA_TOWER` as the end-to-end test with real Python; `python3 -m unittest` in the checks; user guide page | `python/` (1200 Python), `kiseki-config` (250), `kiseki-printer` (500), `kiseki-api` (100), docs | about 2050 |
| **4. Waits, state, handles** | ksk-m19p | `wait.temperature`, `wait.state` off the command thread; `ext.state.set`; move handles with done and print times; the Python `PRINT_START` as a test; web console lists commands (macros and extensions) with help | `kiseki-printer` (700), `kiseki-machine` move sequence (200), `python/` (300), `web/` (200) | about 1400 |
| **5. API namespaces and result overlays** | ksk-i253 | `ext.method.add`; overlay files (needs the config.md overlay layout decided first) and `ext.overlay.write` | `kiseki-printer`, `kiseki-config`, `kiseki-api` | own short design first; about 1500 |

Slice 1 stands alone and unblocks ksk-3f6m (the tower is a macro). It
needs neither sessions nor "accepted" semantics (4.7); those start in
slice 2. Slices 2 to 5 are in order. Not planned (no beans): sensor
streams, per-move hooks, in-process Python, `{}` on console lines.

## 11. Where this differs from older text

| older text | this proposal |
|---|---|
| decisions.md (an earlier design intention): Python in-process on one interpreter thread | separate process (user, 2026-12-03); replaced there |
| the old extension design: two declared API layers | one API plus the `ext.*` namespace and per-extension namespaces (3.1) |
| the old extension design: per-move hooks allowed, batched | out of scope for now (user, 2026-12-03); section 9 |
| config.md "Macros": "Klipper-style G-code macros with Jinja-type templates" | extended G-code in `gcode-macro` nodes of the printer config, `{}` expressions evaluated line by line (section 4); no templates |
| config.md: expression language candidates incl. minijinja, Rhai, Lua, "macros as host extensions" | our own small typed language (4.3); no second scripting engine (user, 2026-12-03) |
| the daemon design: an in-process caller is a participant thread submitting through `DaemonHandle` | the extension bridge is that participant; the interpreter is out of process |
| the daemon design: macros "expand to queued commands" | they run inside the caller's command on the caller's thread, line by line, not as separate queued commands (a separate queued command could be overtaken by another client's) |

## 12. Decisions needed from the user

1. **What awaiting a Python machine call means.** (a) accepted into the
   queue, with backpressure; completion by `idle()` or a handle [(b)
   finished, as `gcode.run` today]. **Recommend (a):** a loop of moves
   stays one continuous run; (b) stops at every move.
2. **One API.** (a) the extension API is the daemon API plus `ext.*`
   methods only hosts may call [(b) a separately declared extension
   layer]. **Recommend (a):** one schema, one fixture check, every new
   method usable by front ends.
3. **A macro or extension command can be the job.** (a) `job.start
   {run}` gives it pause, cancel, progress, journal and the console
   allow-list [(b) only as console commands]. **Recommend (a):** a
   calibration print is a print.
4. **Extension host death during a print.** (a) a command failure: the
   command (and a job it is part of) fails, motion ends in a planned
   stop, the machine stays `ready` [(b) a machine fault (halt)].
   **Recommend (a):** nothing unsafe happened; a halt would add a fault
   kind for a script bug.
5. **Python in this repo and in CI.** (a) `kiseki_ext` lives here, pure
   stdlib, Python 3.11 or later, the daemon puts its copy on
   `PYTHONPATH`; CI requires that Python and runs a few end-to-end tests
   with a real host, the rest on a Rust stand-in [(b) a separately
   published package; stand-in tests only]. **Recommend (a):** one
   version with the daemon while `api` is 0, and only a real interpreter
   tests the loop and the lockstep rule.

6. **Modal state around a macro** (assumed in slice 1, 4.7): (a) `G90`/
   `G91` and `M82`/`M83` set back when a macro ends, `restore-modes=#false`
   to opt out [(b) the caller's, as in a file]. **Recommend (a):** a
   calibration macro's `M83` does not leak into the print that follows.

Decided on 2026-12-03 and no longer asked: macros in the printer config
(KDL), one `END`, no `FOR`, `LET name={...}` in parameter form, `and or
not`, `printer.` state root, extended syntax in macro bodies only, exact
decimal numbers, bools written `true`/`false`.

Who may connect as a host (5.7) stays PROPOSED without a question:
daemon-started hosts by socketpair, hand-started ones only when the
config marks the host `external`.

## As built: slice 1 (ksk-iimw, 2026-12-03)

Section 4 as amended is what was built, on the simulator only (hwtest
258 for the tower on the Ender 3). Where things are:

- `crates/kiseki-config/src/macros/`: `mod.rs` parses `gcode-macro` nodes,
  lexes bodies, compiles them to steps (`StepKind`), resolves `printer.`
  names against the config, checks calls and recursion; `expr.rs` the
  expression lexer, Pratt parser with type check and evaluator;
  `number.rs` the number type (`Num`, over `rust_decimal` 1.43, MIT, no
  default features; adds `arrayvec` and `num-traits` to the build).
- `crates/kiseki-gcode/src/macros.rs`: `MacroRun`, the lazy evaluator:
  one step per call, yields plain lines; frames for nested calls (depth
  8), one `WHILE` pass budget per run (100 000, every level), mode
  restore on end and unwind, `machine_stop` (a fault or shutdown since
  the run started). Three loops run a macro, each looking at its stop
  events before every step: `job.rs` `Runner::run_macro` (a file's
  macro or the job's: cancel, pause, console lines, machine fault),
  `job.rs` `Runner::console_macro` (a console macro during a job, on the
  job's thread: the job's cancel ends it, answered `cancelled`; a fault
  or emergency stop ends it; a pause waits for its end) and
  `Interpreter::run_macro` (console and batch outside a job, one-shot
  modes, a file run by `Interpreter::run`: the caller's `macro_check`,
  in the daemon `machine.abort` and shutdown, and machine fault).
- Load checks added in the fix round: definite assignment of locals (a
  forward data-flow pass over the steps), a `*` outside `{}` in a command
  line (it would be a checksum), a call key given twice; a macro named
  like a one-word `ks` command loads with a warning.
- `job.start {"run": "..."}` (`kiseki-api`, `kiseki-printer`),
  `ks print --run`; a macro job's progress is its `PROGRESS`,
  applied at print time through the job's markers.
- `ks-printer check` reports macro errors with file, line, column.

Deviations from the text above: none of substance. Rounded results
(`/`, `%`, `sqrt` when not exact, `pi`) are tracked as inexact, so
`+ - *` on them round instead of failing; exact values never round
silently. The shipped `PA_TOWER` (in `ender3-skr-mini-eddy.kdl`) adds to
the listing in 7.1 a prime line 5 mm in front of the tower (in the
bed-fit check) and refuses a hotend below 170 °C before it moves. At its
`END` maximum of 2 on that Ender (extruder 10 mm/s, 500 mm/s²) the
planner's advance reserve (7 mm/s, filament acceleration 2.5 mm/s²)
slows the tower's sides to about 67 mm/s² of toolhead acceleration and
caps them at 80 mm/s, above `FEED`; nothing is refused (test
`the_pa_tower_at_the_largest_advance_is_slowed_not_refused`).

### Quoted values and parameter hints (ksk-ic5u, 2026-12-04)

- A `"` right after the `=` of a `KEY=VALUE` word opens a quoted value
  on a line whose command is an extended command or a macro
  (`kiseki_config::macros::quote`); the next unescaped `"` closes it.
  Inside, `\"` and `\\` are the escapes (any other is an error), and a
  space, `;`, `(` and `*` are text. The value is unquoted when bound
  (`bind`) or parsed by a built-in extended command. Unterminated quotes
  and text after the closing quote refuse the call before any line
  runs (`job.start {run}` checks at intake). Classic `G`/`M`/`T` lines
  and the `ECHO`/`ABORT`/`PROGRESS` text are unchanged: no quoting.
- Load time agrees with run time: `lex_line` skips comments outside
  quoted values; a `{expr}` inside a quoted value compiles to
  `Part::Quoted` and is escaped when rendered, so `OTHER T="{msg}"`
  passes any string intact; outside quotes it is inserted as is. Expression
  string literals and `LET` string literals take the same two escapes.
- `param` takes `required=#true` (no default; with a `default` a load
  error; `required=#false` needs a `default`) and `description="..."`;
  `macros.list` carries both (`MacroParamInfo.required`,
  `.description`). The rule is unchanged: a parameter without a default
  is required.

### Brace escapes and computed command words (2026-12-04)

- One scanner (`kiseki_config::macros::braces`) for every place braces
  mean substitution: body lines (`lex_line`, `template`), call arguments
  (`quote::split_words_template`), `IF`/`WHILE`/`PROGRESS` expressions,
  `LET` values and string `default`s. `{{` and `}}` are literal braces,
  a lone `}` and an unclosed `{` are load errors; the first `}` outside a
  string literal closes an expression. The earlier exemptions (a lone
  `}` in a quoted value or quoted `LET` value was text) are gone, so a
  config with such a `}`, or a string `default` such as `"a{b"`, that
  loaded before is now a load error.
  Substituted values are never rescanned. An expression outside quotes
  on a `KEY=VALUE` line (call, extended command, computed line) is a
  `Part::Bare`: a rendered value holding whitespace, `;`, `(`, `)`, `*`
  or `"` is refused at run time instead of being cut by the comment
  scan, so a computed line and the same line written out agree.
- Quoted values are strings (user decisions, 2026-12-04): a quoted `LET`
  value and a string `default` are templates (`Expr::Concat`, each part
  rendered as `ECHO` renders it); `LET n="{x}"` and `LET n="5"` are
  strings. A quoted value given to a number or bool parameter refuses
  the call (`bind`; at load for a body call, `check_call_keys`), and a
  quoted value for a number key of a built-in extended command is an
  error (`kv_words` with the command's text keys). Before, `N="5"`
  converted like `N=5`.
- A command word holding an expression (other than one letter followed
  by one expression, `G{n}`) makes the line a macro-syntax line at load
  (`StepKind::Computed`). At run time `MacroRun` renders it and calls the
  macro its word names (depth limit 8; the load-time recursion check
  cannot see it), or yields `Yield::MacroLine`, which the callers parse
  with `parse_macro_line` (comments outside quotes, quotes kept): an
  extended command runs with its quoted values, a classic command sees
  the quotes, an unknown word follows the unknown-command policy
  (harmless words skipped with a note, others stop the run). The word
  is read after an `N` line number (dropped) and before a comment;
  `ECHO{x}`-style control words are never computed. Before this, a
  line starting with `{` was a load error and `G{n}` was refused as an
  unknown command `G`.

### Structured calls (ksk-cf0f, 2026-12-04)

Supersedes the run-time parts of the two sections above (`Part::Quoted`,
`Part::Bare`, `Yield::MacroLine`, `parse_macro_line`, `quote.rs`).

- One lexer, `kiseki_config::macros::line`: `head` (leading space and
  `( ... )` comments, an `N` line number, the command word), `classify`
  (classic, control, directive, macro, built-in extended, unknown,
  computed; the one place this is decided), `atoms` (comments, `*`
  checksum at run time, braces in a body, quoted values and their two
  escapes) and `words` (the `KEY=VALUE` and bare words). Console, file
  and batch lines, `job.start {"run"}` (`text_line`) and macro bodies
  (`compile_one`) all use it. `kiseki_gcode::parse_line` is a match on
  `text_line`: a classic line arrives as its text from the command word
  on with comments removed, and the classic parser only reads its
  letter-and-number words (`command_name` names the command; it does not
  classify). There is no other comment, line-number or command-word scan.
- A body line with `KEY=VALUE` parameters (macro call, built-in or
  harmless extended command, computed word) compiles once at load to
  `StepKind::Call(CallStep)`: the word (`WordT::Named`, or
  `WordT::Computed` with the word's template and the rest of the line as
  a text template) and one `ArgT` per argument, whose value is literal text,
  a quoted string template, one whole expression, or text mixed with
  expressions. When it runs, `CallStep::args` evaluates them to `Arg`s
  (`ArgValue::Text`, `Quoted`, `Typed`): to `MacroDef::bind` for a
  macro, to `kiseki_gcode::parse_call` for a built-in (yielded as
  `Yield::Command`). A text line is lexed into the same `Arg`s and
  takes the same path, so there is one path for "call this with these
  arguments". Nothing is rendered to text and lexed again.
- Classic lines (`G1 X{x}`, `M117 {msg}`, `G{n}`) stay text templates
  (`StepKind::Command`), rendered and yielded as `Yield::Line` to the
  ordinary parser.
- A computed word that turns out to be `ECHO`, `ABORT`, `PROGRESS` or a
  classic command takes the rest of the line as written (the text
  template, rendered: spacing, quotes and escapes kept); one that is a
  macro or a built-in takes the evaluated arguments, and a bare word
  there is refused as for a written-out call (at load for a literal
  word).
- Every substituted value goes through `macros::substituted`, which
  refuses ASCII control characters: in `Template::render` (text lines,
  computed words and text) and `CallStep::args` (values handed over).
- `line::args_text` writes arguments out for messages only; nothing
  lexes it again.
- One quoted-number message, `macros::quoted_not_text`, for macro
  parameters and built-in keys.

## As built: slice 2 (K-389)

Sections 2, 5.3, 5.4 and 6 without a host process: sessions, the host
protocol, the bridge with lockstep, and a stand-in host in Rust for the
tests. [plugin-interface-proposal.md](plugin-interface-proposal.md) wins
where the two differ, so a plugin's commands come from its `plugin.kdl`,
one host serves one plugin, and there is no `ext.register` and no
`ext.command.add`. How it works: `docs/dev/09-host.md` "Sessions and
extension hosts". Simulator only.

Where things are:

- `crates/kiseki-api/src/ext.rs`: the parameters and results of
  `session.open`, `session.call`, `session.close` and `motion.position`
  (methods of the API for any client), and the host protocol (`ToHost`,
  `FromHost`), which is not in `METHODS`. `ErrorCode::Forbidden` is new.
- `crates/kiseki-gcode/src/plugin.rs`: `PluginHost` and `PluginSession`
  (what the command thread sees of a host and a session),
  `Interpreter::run_session` and `parse_line_with`; `job.rs`
  `Runner::session` for a command inside a job.
- `crates/kiseki-printer/src/core_ext.rs`: the open session, `HostIo`,
  `DaemonHandle::attach_host`, the bridge, `ACCESS` (the table from
  methods to `needs`) and `line_access` (the same for G-code lines).
- `crates/kiseki-gcode/src/outputs.rs`: what a session set on heaters and
  fans, and what its end does about it.
- Tests: `crates/kiseki-printer/tests/integration/ext.rs`, with the
  stand-in in `standin.rs`, and those on a real clock in
  `tests/server.rs`.

The host protocol, one JSON message per frame:

| message | direction | meaning |
|---|---|---|
| `ext.hello {plugin, version}` | to the daemon, first, with an id | answered `{now, lockstep, options}`; a plugin the config does not name, or one that has a host, ends the connection |
| `ext.yield {seen, until}` | to the daemon | nothing is ready. `seen` counts every message read so far; a yield that has not seen all that was sent is ignored, so that a message that crosses it is not lost |
| `ext.log {level, message}` | to the daemon | an event "plugin NAME: ..." |
| any API request | to the daemon | as any client's, within `needs` |
| `ext.invoke {command, params, session}` | to the host, with an id | run a command; the response `{output}` ends it and its session; one that is not understood fails the command |
| `ext.cancel {session, reason}` | to the host | the session has ended; clean up |
| `ext.tick {now}` | to the host | the `until` of the last yield has come |

Decisions of section 12 taken as recommended: 1a (an answer means
accepted), 2a (one API), 4a (a dead host is a failed command).

Deviations and choices:

- `needs "motion"` covers every method that changes the machine: heaters,
  fans and jobs have no word of their own, and a session's G-code reaches
  them anyway. A line that does what `driver-registers` or `overlay`
  names needs that word too (`docs/config.md` "Plugins").
- Inside a session a line cannot call another plugin command, its own
  included.
- The motion queued before a plugin's command runs out before the command
  starts. From the console the command also ends at rest before the next
  line of a macro or batch runs; in a job its motion runs on into the next
  line.
- A host that dies while one of its operations waits on the machine (a
  homing, a heat wait) is acted on when that operation ends. In a paused
  job it is acted on at the resume.
- **PROPOSED**, for the user to confirm: when a session ends because its
  host died, hung or fell silent, or its client left or fell silent, every
  heater whose target the session raised, and that still has the session's
  target, is turned off. An abort by a person, a normal end and an error
  answer keep the targets. A job that fails turns every heater off.
- **PROPOSED**, for the user to confirm: a session is silent after 300 s
  (`SILENT_MAX` in `crates/kiseki-gcode/src/plugin.rs`). Any request of the
  client counts as sending something, not only `session.call`. A command
  that waits longer sets a timer or makes a call that waits.
  A timer or polling therefore keeps a session open, also when its
  command was lost; cancel, abort and `estop` always work.
- **PROPOSED**, for the user to confirm: `machine.abort` also drops a job
  that waits to start behind the command it ends.
- A lower heater target or fan speed that was accepted is applied when the
  motion it waited behind is dropped.
- A refused call cancels the ones received before its answer went out.
- A client's own session holds the idle timeout off only while it runs
  something.
- A `config.reload` ends the hosts whose plugin's options, directory or
  manifest changed. A node that only moved in its file changes nothing.

The seams for what comes next:

- A `HostIo` carries `HostMessage::Text` and `HostMessage::Binary`; both
  count in `seen`. A binary message from a host is refused until K-752 and
  K-757 use it. Streams need a bounded lane of their own there: the present
  one ends a host at 4096 waiting messages.
- A handle for a move (K-1279) is a further field of `SessionCallResult`,
  the result type of `session.call` alone.

## As built: `exec` hosts (K-751)

Sections 5.2, 5.4 and 5.7 for a program that a manifest names with
`extension exec=`, and the client crate `kiseki-ext`. How it works:
`docs/dev/09-host.md` "Sessions and extension hosts"; for a plugin's
author: `docs/config.md` "Writing a plugin in Rust". Simulator only.

Where things are:

- `crates/kiseki-ext`: the client crate; `examples/tune` a plugin.
- `crates/kiseki-printer/src/core_host.rs`: `SocketIo` (the `HostIo` over a
  socket), the process and the supervisor.
- `crates/kiseki-api/src/ext.rs`: the frames, `ext.restart`, `HostState`.
- Tests: `tests/integration/host_process.rs` with the program
  `test-plugin/main.rs`, and `tests/signal.rs` for a daemon that is killed.
  The stand-in host of `standin.rs` uses the client crate too.

Deviations and choices:

- The connection is the program's standard input, not `--fd N`: it needs no
  argument, and passing another descriptor would take `unsafe`.
- The first step to end a host is to close its connection, before SIGTERM.
  The daemon waits 1 s for each step, not 2 s.
- Every end that was not asked for is a crash, an exit with status 0 and a
  program that is missing included. The pauses are 1, 2, 4 and 8 s; the
  fifth crash within 10 minutes is the last, so 30 s is never reached.
- A `config.reload` tries a host again that was given up, also when the
  config is unchanged. A valid config is needed.
- `ext.restart` is refused while the host has a session, and to plugins.
- The state document has `ext.hosts.<plugin>`; the object model has the
  same as `daemon.ext_hosts`. The plugin name `hosts` is therefore
  reserved.
- A plugin with `extension python=` is `failed` with "not supported yet".
- No host run by hand (`external #true`) is accepted.
- A host in another language that hangs when the daemon is killed by
  SIGKILL stays until somebody ends it. The client crate ends its own
  process and its process group.
- A host that was at work before its session began keeps the 60 s of a host
  without a session: the shorter limit would kill a host that does nothing
  wrong when a command arrives.
- A host stopped by a signal (SIGSTOP) counts as hung only once it has a
  message it has not read. One that waits for a long `idle` is ended about
  10 s after the motion has finished.
- A supervisor that panics leaves its process unreaped. `ks-printer` ends on
  any panic, so this concerns only a program that embeds the daemon.
- The state a host can follow does not show that an axis was homed again
  while it was homed, nor can a host open a session during a print.

For the Python host: a manifest's `python=` needs only a command line in
`start` of `core_host.rs`; the process, its frames and its supervision are
the same.

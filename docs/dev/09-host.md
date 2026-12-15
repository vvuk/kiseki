# 9. Host

The host side is a set of library crates with one front end for a whole
printer, `ks-printer`. It runs either as a long-lived daemon or as a
one-shot command (`check`, `run`, `exec`), through the same core.
`ks` is the daemon's client. `ks-device` is the device-level
debug tool, which talks to one device without a printer config.

API tokens and extensions are designed but not built
([`docs/extensions-and-api.md`](../extensions-and-api.md)). The object
model is built ("State and sessions" below), except extensions
publishing into it.

The reference is [`docs/host-architecture.md`](../host-architecture.md).

## Layers

```mermaid
flowchart TB
    CLI["ks-printer (daemon, one-shot),<br/>ks-device"]:::host
    GC["kiseki-gcode<br/>Interpreter, Job"]:::host
    MA["kiseki-machine<br/>Machine"]:::host
    HO["kiseki-host<br/>Client, Hub, ClockModel"]:::host
    LK["kiseki-link<br/>serial, CAN, in-memory"]:::wire
    CF["kiseki-config<br/>PrinterConfig"]:::host
    BD["kiseki-board<br/>Board"]:::host
    CLI --> GC --> MA --> HO --> LK
    CLI --> MA
    CF --> MA
    BD --> CF
```

| layer | responsibility | does not know about |
|---|---|---|
| `kiseki-link` | carrying datagrams over one transport | messages |
| `kiseki-host` | one device: requests and replies, events, its clock model, streaming, the mirror; the relay hub across devices; driver configuration | printers, axes, G-code |
| `kiseki-board`, `kiseki-config` | files in, typed and validated configuration out; no device I/O | devices at run time |
| `kiseki-machine` | the printer: bring-up, state, faults, kinematics, planning, homing, thermal control | G-code syntax |
| `kiseki-gcode` | G-code words and modal state; print jobs | anything below `Machine` |
| `kiseki-printer`, `kiseki-device`, `kiseki-cli` | argument parsing, printing, signals; the daemon's API, command queue, files and journal; the client of the API | |

Every G-code command maps to one or a few `Machine` calls. G-code is one
front end of the core API, not a special path.

Modal state stays in the `Interpreter`: `G90`/`G91`, `M82`/`M83`, the
G-code E position, the `G92` offsets and the firmware retraction state.
The speed and flow factors and the live G-code offset are shared cells
(`MotionFactors`, `GcodeOffset`) that the daemon session gives to the
console interpreter and every job's; the interpreter reads them when it
plans a move. The machine sees only ordinary moves. This
state describes what has been queued, so the interpreter resets the parts
that depend on queued motion whenever the machine drops its queue, which
it detects through `Machine::motion_drops`.

**Arcs.** `G2` and `G3` never reach the machine as arcs. The G-code layer
(`crates/kiseki-gcode/src/arc.rs`) cuts each arc into chords of equal
angle: as few as keep every chord within 0.01 mm of the true arc, and at
most 1024. The last chord ends exactly on the commanded point.

* `Interpreter::arc_begin` checks everything it can before anything
  moves: that X and Y are homed, the geometry, and that every chord end is
  inside the axis limits. A malformed arc therefore queues nothing and
  changes no modal state.
* `Interpreter::arc_step` queues one chord through the same code path as
  a `G1`, so `G92`, `M220`/`M221`, the limits and the cold-extrusion guard
  apply unchanged. E is shared out by chord length, and Z changes linearly
  along the arc.
* The job runner steps an arc itself and serves cancel, pause and console
  lines between chords. A long arc therefore does not hold up job control.

## Configuration

A printer config (KDL, `kiseki-config`) names devices, each with a board file
and a link, and describes steppers, kinematics, axes with endstops and
homing, the extruder, heaters, fans, the probe, Z tilt and bed mesh. Resources
are named as `device:resource` (`main:X-STOP`, `tool:Probe.1`); the loader
resolves each against the board file and reports errors with file, line,
column and a did-you-mean suggestion (`kiseki-kdl`).

A board file (`kiseki-board`) describes one board: MCU, flash, bootloader,
links, steppers and their drivers, heaters, fans, thermistors, inputs,
headers and jumpers. It is used twice: by the firmware build, which
generates the pin tables from it, and by the host, which resolves config
names against it.

A hash ties the two uses together. The device reports the *build hash* it
was built with: the board file's hash, the name of the chosen link and the
image's firmware options. The host computes the same hash from the config
and refuses a mismatch.

Formats: [`docs/config.md`](../config.md),
[`docs/board-definition.md`](../board-definition.md). The user guide has a
worked example.

## The machine state machine

Code: [`crates/kiseki-machine/src/machine.rs`](../../crates/kiseki-machine/src/machine.rs)
`State`, `Machine`.

```mermaid
stateDiagram-v2
    [*] --> Disconnected
    Disconnected --> Connected: connect
    Connected --> Configured: configure
    Configured --> Ready: enable
    Ready --> Configured: disable
    Ready --> Faulted: any fault
    Faulted --> Connected: recover
    Faulted --> Shutdown: shutdown
    Shutdown --> [*]
```

The diagram shows the main path. A fault can also occur in `Connected` and
`Configured`; `recover` returns to `Ready`, `Configured` or `Connected`
depending on what the devices still hold; `shutdown` is possible from any
state.

| transition | what happens |
|---|---|
| open links (`open_links`) | every device of the config claimed first (one exclusive lock per device, below); serial ports opened by path or by USB device id; on each CAN interface the discovery procedure assigns node ids and matches the configured device ids |
| `connect` | every link goes behind one relay hub; identify and describe; checks against the config: device id, **device build hash**, link kind, every used motor and input exists, queue depth, each stepper's driver; clocks synchronised |
| `configure` | any motor left enabled by an earlier session is released; every TMC2209 is configured and verified from the config, then marked configured on its device |
| `enable` | every configured motor energised; wait for the settle time |
| `disable` | all released; homing is lost, because released motors can be moved by hand |
| any fault | halt every reachable device, heaters to 0, homing lost, state `Faulted(reason)`. Drivers keep their enable state |
| `recover` | clear every device's fault, re-read every motor's position, and return to `Ready` (motors still enabled), `Configured` (released) or `Connected` (a driver lost its configuration); homing stays lost |
| `shutdown` | halt and release everything; final (`Shutdown` can be entered from any state) |

If a bring-up fails after the first device has answered, every device
that was started is made safe before the error is returned: halted,
heaters off, motors released.

**One owner per device.** Every host open of a device first takes an
exclusive lock (`kiseki_link::owner`): a non-blocking `flock` on a lock
file per device node, USB identity, CAN interface and CAN id. The lock
files are in `$KISEKI_LOCK_DIR`, or `/run/lock/kiseki` for root, or
`$XDG_RUNTIME_DIR/kiseki`. All devices of a config are claimed before any
is opened. A second daemon or `ks-device` is refused before it sends a
byte. The kernel drops the lock when the owner exits, so there are no
stale locks to clean up.

**Liveness.** Each device halts and releases its drivers when its
host-loss timer runs out ([chapter 3](03-wire-protocol.md)). The machine
keeps the timer running with the lifeline `kiseki/host/alive`, which its
background clock exchanges use, and sends one at least every 250 ms during
long waits. Reads never restart the timer, so a monitoring tool cannot
keep a dead host's motors energised.

Input pulls, heaters, fans and the probe are also configured on the devices
during bring-up. Moves and homing need `Ready`. A move refuses unhomed axes and targets
outside the axis limits.

The exception is a force-move (`Machine::force_move`, G-code
`FORCE_MOVE`): a relative X/Y/Z move, homed or not, with no limit check,
which unhomes every axis it moves. It is how Z is brought down to the bed
for eddy calibration.

Toolhead velocity and acceleration can be lowered at run time for later
moves (`Machine::set_toolhead_limits`, G-code `SET_VELOCITY_LIMIT`), up to
the config's values. Homing, probing and other moves that the machine
makes by itself always use the config's values.

**Refused versus faulted.** Anything that can be decided before the first
segment is sent is a *refusal* (`MachineError::Refused`, `OutOfLimits`,
`NotHomed`, ...): nothing was sent and state is unchanged. Anything that goes
wrong after that is a *fault*: a device fault event, a failed link, a device
that stops answering, a position that does not match the mirror. The policy
is the simplest safe one: halt everything.

While `Faulted`, a timer releases the drivers after
`faulted-release-timeout` (10 minutes by default), so a machine left faulted
does not hold current forever.

## The print-time queue

Code: [`crates/kiseki-machine/src/queue.rs`](../../crates/kiseki-machine/src/queue.rs).

Two threads split the work at the planner.

```mermaid
flowchart TB
    Q1["Command thread:<br/>queue_move, queue_dwell, queue_action"]:::host
    P["Motion thread: pending, up to 64 items"]:::host
    W["Motion thread: lookahead window,<br/>up to 1024 moves or 2 s"]:::host
    C["Motion thread: commit moves<br/>starting within 250 ms"]:::host
    S["Motion thread: segments,<br/>sent under credit"]:::host
    D["Device queues"]:::device
    Q1 --> P --> W --> C --> S --> D
```

* The **command thread** reads G-code and calls `queue_move`, `queue_dwell`
  and `queue_action`. Those return at once unless too much is pending (64
  items or 250 ms of motion, `PENDING_AHEAD`).
* The **motion thread** keeps a **window** of moves (at most 1024 moves or
  2 s of planned motion, `MAX_PLANNED_AHEAD`) that it re-plans as moves
  arrive. A move is **committed**, meaning its segments are generated and
  queued for sending, once it starts less than the **horizon** (250 ms) ahead
  of print time. Later moves stay re-plannable.
* A **run** is one stream per motor on every device, from rest to rest,
  started at one host instant with a lead of 100 ms or more. Motors that do
  not move get hold segments so every device stays in step.

**The no-underrun invariant.** The window always ends at rest, and appending
moves only raises speed limits, so every committed prefix leads to rest. A
healthy host therefore only has to keep each device queue fed. If input
pauses, the queued path runs out at rest and the streams end cleanly; the
next move starts a new run.

**Queue-time guarantee.** The margin that matters is how much motion each
device still holds. The planner merges segments, emits them ahead of time,
and where a device's queue could not hold 100 ms of motion
(`QueueOptions::min_queue_time`) at the current segment density it lowers the
path speed. `MotionStats` records the least queued motion per device; `ks-printer exec --file --stats` and
`ks batch --stats` print it after a run.

**Flush points.** `wait_idle` (G-code `M400`), `home`, `move_to` and
`disable` wait for the queue to run out first.

**Print-time actions.** `queue_action(lead, f)` runs a closure on the motion
thread at the print time of its place in the queue. Heater and fan commands
in G-code (`M104`, `M140`, `M106`, `M107`) use it, so they take effect at
their point in the print and not when the line was read.

**Stops.** A fault drops everything queued. A requested stop
(`Machine::stop_motion`, used by job cancel) is not a fault: the window is
cut to the shortest stop along the path and the machine stays `Ready` and
homed.

**Cold extrusion.** A real machine refuses to extrude unless the tool heater
is above its minimum extrusion temperature (`ExtrusionGuard`); simulated
printers allow it.

## The clock model

Code: [`crates/kiseki-host/src/clock.rs`](../../crates/kiseki-host/src/clock.rs)
`ClockModel`, `TickExtender`.

Each `kiseki/clock` exchange gives a send time, the device's tick and a
receive time. The midpoint is taken as the host time of the reading.

`ClockModel` fits `tick = offset + rate * t` by least squares. It keeps
the last 128 samples and fits only the fastest of them, those with the
shortest round trips. A reply that waited for a USB poll frame has a late
midpoint, so slow samples are left out.

`uncertainty(at)` is a high-confidence bound on the model's error at a
given instant. It grows with the distance from the sampled interval, which
is why a triggered move takes extra samples after the trigger. When the
samples stop following one line, for example after a step in the rate, the
model restarts the fit from the recent samples.

The model cannot see a constant asymmetry between the two directions of a
link. "Clock maintenance" in `docs/host-architecture.md` lists everything
the model rests on.

Device ticks are 32 bits on the wire and wrap, every 537 s at 8 MHz.
`TickExtender` widens them to 64 bits. After a long gap without samples
the model drops its old samples and starts over.

The machine samples every device's clock in the background. The queue
takes its samples asynchronously, so a slow link never delays the feeding
of another device.

## Print jobs

Code: [`crates/kiseki-gcode/src/job.rs`](../../crates/kiseki-gcode/src/job.rs)
`Job`, `JobHandle`, `JobState`, `JobStatus`.

A job is a loop over the `Interpreter` with a state machine around it.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Running
    Running --> Pausing: pause
    Pausing --> Paused: motion at rest
    Pausing --> Running: resume
    Paused --> Running: resume
    Running --> Cancelling: cancel
    Pausing --> Cancelling: cancel
    Paused --> Cancelling: cancel
    Cancelling --> Cancelled
    Running --> Done: end of file
    Running --> Failed: error or fault
```

`JobHandle` only sets flags and never blocks, so a keyboard thread or a
signal handler can use it. The runner looks at the flags between lines,
between the steps of a macro and between the chords of an arc.

* **Pause** stops reading lines; queued motion runs to its end at rest;
  heaters keep their targets. There is no park move or retract.
* **Cancel** stops motion along the path (`stop_motion`), turns heaters and
  free fans off, leaves the machine `Ready` and homed.
* **Progress** distinguishes what has been *read* from what has *executed*:
  markers queued as print-time actions report execution.

## Telemetry and the monitor

Code: [`crates/kiseki-machine/src/telemetry.rs`](../../crates/kiseki-machine/src/telemetry.rs)
(the tap), [`crates/kiseki-telemetry`](../../crates/kiseki-telemetry/src/lib.rs)
(record types), [`crates/kiseki-monitor`](../../crates/kiseki-monitor/src/lib.rs)
(history, feed, recordings), [`crates/kiseki-printer/src/monitor.rs`](../../crates/kiseki-printer/src/monitor.rs)
(the feed in the daemon), [`crates/kiseki-cli/src/monitor_cmd.rs`](../../crates/kiseki-cli/src/monitor_cmd.rs).

The **tap** is a sampler thread inside the host that hands newline-delimited
JSON lines to an in-process sink: a `hello` record, then a `snap` 20 times a
second and derived `event`s. Without telemetry (`--no-telemetry`, a one-shot
without `--telemetry`) nothing is constructed, and with no sink attached
nothing is sampled. It is a diagnostic stream, not the host's public API.

The sink's reader is the **feed** inside the daemon process: a thread keeps
the history (a byte budget) and the daemon's TCP port serves it at
`/monitor/ws` and `/monitor/history`, with its panics contained. The
crate `kiseki-monitor` is the library of it; it shares only the record types
with the host. `ks monitor` is the terminal UI and recorder
(a WebSocket client of that port), and `ks-printer replay` serves a
recording with the same feed code and the built `web/` front end.

Reference: [`docs/monitor.md`](../monitor.md).

## The daemon

Code: [`crates/kiseki-printer`](../../crates/kiseki-printer/src/core.rs),
[`crates/kiseki-api`](../../crates/kiseki-api/src/lib.rs),
[`crates/kiseki-httpd`](../../crates/kiseki-httpd/src/lib.rs).

`ks-printer` wraps the layers above in a long-running process. It owns
one `Machine`, the console's `Interpreter` and the running `Job`, and
serves a JSON API to several clients. It adds no motion, thermal or
protocol behaviour of its own.

```mermaid
flowchart LR
    cli["ks<br>(client, console)"] -- "Unix socket, JSON lines" --> srv
    oneshot["one-shot run / exec<br>(oneshot.rs)"] -- "LocalClient" --> intake
    web["web #/control"] -- "WebSocket /api/ws" --> srv
    srv["server threads<br>(real time)"] -- "inbox" --> intake
    intake["intake<br>reads, estop,<br>job pause/resume/cancel"] -- "queue (64)" --> command
    command["command thread<br>console, typed calls, Job::run"] --> machine["Machine"]
    intake -- "halt" --> machine
    publisher["publisher<br>state document, events"] --> machine
    publisher -- "topics" --> srv
    intake -- "files queue (64)" --> files["files thread<br>list, delete"]
    command -- "newest record" --> journal["journal writer<br>job.json"]
    intake -- "console line<br>(job running)" --> command
```

### Threads

The core (`core.rs`) takes time and blocks only through `kiseki-time`, so
it runs in virtual time in the tests. It has five threads:

| thread | does |
|---|---|
| command | Everything that changes the machine: console lines, typed calls and the print job, one at a time. |
| intake | Takes requests from the server. Answers reads and the immediate commands itself and queues the rest for the command thread. |
| publisher | Rebuilds the object model and the state document (a view of the model) and pushes them, as deltas and as the document, and the events to subscribers. |
| files | Lists and deletes files, so that directory I/O never sits in front of an emergency stop. |
| journal writer | Writes the job journal to disk. |

The server (`server.rs`) is the one module that uses real sockets. Its
threads never touch the machine. They push requests into an inbox that the
intake reads.

### Commands

**One queue.** Everything that changes the machine runs on the command
thread, one command at a time, so all clients share one modal G-code
state. A print job occupies the command thread, and other queued commands
are refused meanwhile.

**Immediate commands.** The emergency stop and job pause, resume and
cancel are handled by the intake and never wait for the queue.

**The emergency stop is a latch.** The stop is `Machine::halt`: heaters
off, every device halted, the machine `Faulted`, motors kept enabled. It
always halts, cancels every queued command, and stays set until a
`machine.recover` that was requested after it has succeeded. The latch is
kept on disk and spans sessions and restarts. A machine that appears while
the latch is set is halted at once. A recover that was already on its way,
or an `M999` in a job file, cannot undo a stop.

**Console lines during a job.** While a job runs, the command thread is
inside `Job::run`, so a `gcode.run` request cannot use the queue. The
intake hands the line to the job's console inbox (`JobHandle::inject`).
The runner executes waiting lines whenever it checks its flags, under an
allow-list: heater and fan changes, reports, the speed and flow factors,
the live offset and a few others. Anything that moves, changes modal state
or waits is refused.

**Abort and clear.** `machine.abort` ends the running console command
without setting the latch and is refused during a job. `queue.clear` drops
the commands that are waiting.

### State and sessions

**State.** Everything published is an **object model**: one object per
configured thing (`heaters.bed`, `fans.part`, `toolheads.t0`, ...) plus
singletons (`daemon`, `machine`, `motion`, `toolhead`, `job`, ...), each
of a kind with a fixed set of fields
([`docs/api-object-model-proposal.md`](../api-object-model-proposal.md)).
The kinds are structs in `kiseki-api` (`objects.rs`); the model is built
from the publisher's look by one builder per kind (`model.rs`) at least
every 250 ms and after every command. The typed state document is a view
of the model (`Model::state_doc`), answered by `state.get`; there is no
`state` topic any more (subscribing to it is refused like an unknown
topic). `objects.get` reads any subset by id and field
path; `objects.subscribe` sends the full values once and then per
connection only what changed (topic `objects`), never for diagnostic
fields alone, and queued before the answer to the command that caused it. The
web pages (`web/src/lib/api/objects.ts`) and `ks`
(`kiseki_api::objects::Mirror`) keep a copy from the subscribe answer and
the deltas; `ks` prints the state document built from its copy.
`objects.schema` describes every field with type, unit and class, derived
from the Rust types with `schemars`. Events, the shared console and job
progress are further topics. The publisher never waits for the machine
lock (`Machine::try_status`, which also returns the limits in force and
the input shapers). During a long operation such as a homing approach the
model still advances, and `machine.age_s` (the document's
`machine_age_s`) gives the age of its machine part.

**Sessions.** The command thread brings the machine up through a *link
source*, either simulated or real. With no session it tries again every
2 s. After a fault or a lost link it waits for an explicit
`session.reconnect`, which shuts the machine down, with motors released,
and brings up a new one.

**Reload.** `config.reload`, or SIGHUP, runs on the command thread. An
unchanged file does nothing, a broken file changes nothing, and a changed
file ends the session through the reconnect path and starts a new one with
the new config.

**Eddy calibration** (`eddy.rs`). `eddy.start`, `eddy.status`,
`eddy.accept` and `eddy.abort` run a calibration session. During a session
the machine layer refuses X/Y motion, and Z is brought to the bed with
`machine.force_move`
([`docs/eddy-calibration-daemon-proposal.md`](../eddy-calibration-daemon-proposal.md)).

**The live G-code offset.** `SET_GCODE_OFFSET` and the immediate
`gcode_offset.set` and `gcode_offset.adjust` requests keep one user offset
per daemon session, separate from `G92`. The G-code layer adds it to every
move target, before bed-mesh compensation
([`docs/gcode-offset-proposal.md`](../gcode-offset-proposal.md)).

**Speed and flow factors** (K-685,
[`docs/explicit-actions-proposal.md`](../explicit-actions-proposal.md)
"As built: slice 2"). `kiseki_gcode::MotionFactors` is a second session
cell built like the offset: `M220 S`/`M221 S` lines of any stream write
it when they are read, `factors.set {speed?, flow?}` (percent, 1 to 1000)
writes it on the intake in every state (`core.rs`, the `FactorsSet` arm:
no machine lock, published with `refresh(false, ..)`).
`Interpreter::linear` reads it once per call, so a change applies from
the next `G1` and the next chord of an arc; moves already queued keep
theirs. `Job::run` resets it to 100 % at the start and at every end.
The `factors` object of the model shows it.

**Control page methods** (`core.rs`, `jog`, `action_intake`,
`actions_loop`, `off_all_not_idle`, `Command::off_all`). `machine.jog` is queued and runs on the
command thread: the queued pose plus the distances, one
`Machine::queue_move` (which refuses an unhomed axis, a target outside the
limits and a cold extrusion, queueing nothing), then `wait_idle`. It goes
around the console interpreter, so the console's `G90`/`G91`, its G-code
E and its offset bookkeeping are untouched and no G-code offset applies.
`heater.set_target` and `fan.set` are output actions (K-683,
[`docs/explicit-actions-proposal.md`](../explicit-actions-proposal.md)
"As built: slice 1"): the intake refuses them by state from the published
snapshot and `live` (never the machine lock), checks the name and range
against the config, and hands them to the `daemon-actions` thread with
`estop_seq`, the stop epoch and the recover counter (`recover_gen`,
bumped by `machine.recover`, `session.reconnect` and `config.reload`) as
they are; the thread calls
`Machine::set_temperature_action` / `set_fan_action`, which check and set
under one machine-lock hold. Each makes a `console` entry
(`fan.set part 0.50`) and, when it changed something, an `info` event.
`heater.off_all` is a convenience, not a safety stop (`estop` is; user
decision 2026-12-07): queued, so heater changes queued before it run first,
and taken at intake only while the printer is idle (`off_all_not_idle`,
reading daemon state only, never the machine lock): summary `idle` (a
machine as last seen Connected, Configured or Ready, no job printing,
paused, starting or cancelling), no emergency stop latched, no eddy
calibration session, and nothing running on the command thread. A command
counts as ended once the command thread has answered it (`Shared::respond`
clears `running_req` for that thread's answer only, not for another
request that reuses the id), so a call sent right after an answer is not refused for the
instant before the command thread clears `running`. Refused otherwise
(`state`, with the reason; faulted and latched included: the fault turned
every heater off). On the command thread (`Command::off_all`) the printer
is checked again: no job, a machine Connected, Configured or Ready, no
latch, no eddy session (a command queued before it may have opened one);
not idle, the machine is faulted with the reason through `Machine::halt`,
which turns every heater off as every fault does; already faulted, answered
`fault`. Idle: `Machine::turn_off_heaters`. Test hook
`DaemonHandle::hold_commands` (feature `test-hooks`) lines commands up in
the queue with nothing running, `hold_after_command` holds the command
thread between an answer and the command's end ([`docs/daemon-front-door-proposal.md`](../daemon-front-door-proposal.md)
section 14).

### Files and the job journal

Uploads (`PUT /api/files/NAME` on the TCP port) run on the server's
connection threads. A file is written under a temporary name, synced and
renamed. Uploads and deletes are refused for the file of the running job.
`GET /api/files/NAME` (and `HEAD`) answers a listed G-code file as an
attachment, streamed from the opened handle (`files::open_download`:
regular file, not a symbolic link, the same inode as looked at), with the
upload's `Origin` rule.

The command thread records the job at its start, on state and layer
changes and at its end. It hands the record to the journal writer and
never waits for the disk. The writer stores it in `job.json`. If the
daemon starts and finds an unfinished journal, it shows that job as
`interrupted`. It never resumes it.

### One-shot commands

`check`, `run FILE`, `exec LINE...` and `exec --file FILE` bring up the
same core, by default without a listener and in a temporary data
directory. They run one command through an in-process client
(`LocalClient`, `oneshot.rs`) and end through the daemon's shutdown. Under
`--sim` they run virtual time as fast as possible.

### Shutdown order

`Daemon::stop` works in an order that keeps the machine safe even if the
disk hangs:

1. Cancel the job or abort the console command. If that takes longer than
   1 s, halt the machine.
2. Stop the intake and the publisher.
3. The command thread closes the session (`Machine::shutdown`): heaters
   off, devices halted, motors released.
4. Only then stop the journal writer and the files thread, which never
   touch the machine.

### The client

`ks` puts one command on a connection (`client.rs`) and renders
the answer with `kiseki_api::text`. The console (`console.rs`) keeps one
connection open. While a line waits for its answer, the console still
sends immediate commands such as `estop` and `abort` on the same
connection, and the intake answers them without the queue. The console has
three front ends behind one trait: plain lines for a pipe, a line editor
for a terminal (`editor.rs`, `term.rs`) and the full-screen TUI
(`tui.rs`).

### Tests

The tests drive the core in virtual time through `LocalClient`, without
sockets. They are in `crates/kiseki-printer/tests/`:

| file | covers |
|---|---|
| `daemon.rs` | the command queue, the stop latch, state |
| `devices.rs` | a device that is absent, lost or returns |
| `control.rs` | reload, abort, clear, the event log |
| `files.rs`, `upload.rs` | files and the journal; uploads on real sockets |
| `batch.rs`, `eddy.rs`, `gaps.rs` | `gcode.batch`, eddy sessions, the calibration and probing methods |
| `oneshot.rs`, `oneshot_bin.rs` | the one-shot commands |
| `real_device.rs` | the binary in real time against a simulated printer on a pty |

The client's tests are in `crates/kiseki-cli/src/tests_client.rs` and
`crates/kiseki-cli/tests/client_bin.rs`.

The TypeScript types of the web pages are checked against the Rust types
through a fixture (`crates/kiseki-api/tests/fixture.rs`,
`web/src/lib/api/schema-check.ts`).

References: [`docs/daemon-proposal.md`](../daemon-proposal.md),
[`docs/binaries-proposal.md`](../binaries-proposal.md) and the user
guide's [Running Kiseki](../user/06-running-kiseki.md).

## Virtual time

Code: [`crates/kiseki-time/src/lib.rs`](../../crates/kiseki-time/src/lib.rs).

Host code never calls the OS clock, never sleeps and never blocks on a
standard-library primitive directly. Every timestamp, sleep, timeout and
blocking wait goes through a `kiseki_time::Clock`, which is either **real**
or a handle to a virtual **`World`**.

A `World` is a deterministic discrete-event scheduler. Host threads remain
OS threads but hold a run token: only one runs at a time, and it gives the
token up only when it blocks through the clock. Simulated devices and link
deliveries are scheduled callbacks. When every thread is blocked, virtual
time jumps to the next event.

This gives three things:

* **Determinism.** The same inputs give the same interleaving and the same
  timestamps on every run, whatever the OS scheduler does. End-to-end tests
  with several devices, drifting clocks and link jitter are repeatable to the
  bit.
* **Exact bounds.** A test can assert a latency bound derived from the
  injected delays, with no margin for scheduling noise.
* **Speed.** A simulated print runs tens to hundreds of times faster than
  real time.

The rule is enforced by `clippy.toml` (`disallowed-methods`: `Instant::now`,
`thread::sleep`, `thread::spawn`, condition-variable waits, channel receives
and more), which is part of `cargo clippy --workspace --all-targets`. Code
that is real-time by nature (real transports, `kiseki-time` itself) opts out
explicitly.

A virtual world fails fast instead of hanging: a deadlock, a panicking
callback or a thread holding the run token across a real sleep each panic
every participant with a message naming the threads involved.

**Limitation.** In virtual time the host is infinitely fast. "The host was
too slow to feed a stream" cannot happen in a virtual test. Only the few
real-time tests cover it ([chapter 10](10-simulator-and-tests.md)).

## Invariants

| invariant | why |
|---|---|
| the firmware's device build hash equals the one computed from the board file and link the config names | pin and input numbering on both sides come from that file and link |
| a move is refused before anything is sent, or the machine faults | no half-sent motion in an unknown state |
| the planned window always ends at rest | no underrun from missing input |
| host code takes time only from `kiseki-time` | determinism of every simulated test |
| the machine's shared state is locked with `kiseki_time::Lock`, never a std mutex held across a wait | a blocked std mutex would stall a virtual world |
| any machine fault sends duty 0 to every heater first | heaters must not outlive a faulted machine |
| a device is opened only by the process holding its lock | two hosts on one board would kill a print or drop an unbraked Z |
| reads never restart a device's host-loss timer | only a live host may keep motors energised |

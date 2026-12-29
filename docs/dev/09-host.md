# 9. Host

This chapter explains the host side of Kiseki: the layers of library
code between the device links and G-code, the machine and its states, the
print-time queue, the clock model, print jobs, the daemon `ks-printer`
with its API, and the front ends that talk to it. It ends with virtual
time, which every host test runs in. Read
[chapter 3](03-wire-protocol.md) for the wire protocol and
[chapter 4](04-motion.md) for segments and the mirror first.

The reference for the machine layer is
[`docs/host-architecture.md`](../host-architecture.md). How to run the
programs is in the user guide, in
[Running Kiseki](../user/06-running-kiseki.md).

## Layers

The host is a stack of library crates under one daemon, `ks-printer`.
Every front end is a separate program and a client of the daemon's API.

```mermaid
flowchart TB
    FE["ks, ks-tui, web app,<br/>ks-moonraker, ks monitor"]:::host
    PR["kiseki-printer<br/>ks-printer: daemon, one-shot modes"]:::host
    GC["kiseki-gcode<br/>Interpreter, Job"]:::host
    MA["kiseki-machine<br/>Machine"]:::host
    HO["kiseki-host<br/>Client, Hub, ClockModel"]:::host
    LK["kiseki-link<br/>serial, CAN, in-memory"]:::wire
    CF["kiseki-config, kiseki-board"]:::host
    FE -- "kiseki-api over a Unix socket or WebSocket" --> PR
    PR --> GC --> MA --> HO --> LK
    PR --> MA
    CF --> MA
```

| layer | responsibility | does not know about |
|---|---|---|
| `kiseki-link` | carrying datagrams over one transport; one owner per device | messages |
| `kiseki-host` | one device: requests and replies, events, its clock model, streaming, the mirror; the relay hub across devices; driver configuration | printers, axes, G-code |
| `kiseki-board`, `kiseki-config` | files in, typed and validated configuration out | devices at run time |
| `kiseki-machine` | the printer: bring-up, state, faults, kinematics, planning, homing, probing, thermal control | G-code syntax |
| `kiseki-gcode` | G-code words and modal state; macros; print jobs | anything below `Machine` |
| `kiseki-printer` | the daemon: the API, the command queue, files, the job journal, access control; the one-shot modes | how a client shows things |
| `kiseki-api` | the API's wire types and their text rendering; no I/O | sockets |
| front ends | showing state and sending requests | the machine |

`kiseki-time` sits under all of them: every timestamp, sleep and
blocking wait of host code goes through it ("Virtual time" below).
`ks-device`, the device-level debug tool, uses `kiseki-host` directly
and needs no printer config.

Every G-code command maps to one or a few `Machine` calls. G-code is one
front end of the machine's API, with no special path into it.

### The G-code layer

Modal state stays in the `Interpreter`: `G90`/`G91`, `M82`/`M83`, the
G-code E position, the `G92` offsets and the firmware retraction state.
This state describes what has been queued. When the machine drops its
queue, the interpreter resets the parts that depend on queued motion. It
detects the drop through `Machine::motion_drops`.

Two values are shared across every G-code stream of a daemon session:
the speed and flow factors (`MotionFactors`) and the live G-code offset
(`GcodeOffset`). Each is a cell that the session gives to the console's
interpreter and to every job's. The interpreter reads the cells when it
plans a move, so a change applies from the next move; moves already
queued keep their values. The machine sees only ordinary moves. A job
resets the factors to 100 % at its start and at its end. The live offset
(`SET_GCODE_OFFSET`) is separate from `G92`; the interpreter adds it to
every move target before bed-mesh compensation.

**Arcs.** `G2` and `G3` never reach the machine as arcs. The G-code
layer (`crates/kiseki-gcode/src/arc.rs`) cuts each arc into chords of
equal angle: as few as keep every chord within 0.01 mm of the true arc,
and at most 1024. The last chord ends exactly on the commanded point.

* `Interpreter::arc_begin` checks everything it can before anything
  moves: that X and Y are homed, the geometry, and that every chord's end
  is inside the axis limits. A malformed arc therefore queues nothing and
  changes no modal state.
* `Interpreter::arc_step` queues one chord through the same code path as
  a `G1`, so `G92`, `M220`/`M221`, the limits and the cold-extrusion
  guard apply unchanged. E is shared out by chord length, and Z changes
  linearly along the arc.
* The job runner steps an arc itself and serves cancel, pause and console
  lines between chords, so a long arc does not hold up job control.

## Configuration

A printer config (KDL, `kiseki-config`) names devices, each with a board
file and a link, and describes the steppers, the kinematics, the axes with
their endstops and homing, the extruder, heaters, fans, the probe, Z tilt
and the bed mesh. Resources are named `device:resource` (`main:X-STOP`,
`tool:Probe.1`). The loader resolves each name against the board file and
reports errors with file, line, column and a did-you-mean suggestion
(`kiseki-kdl`).

A board file (`kiseki-board`) describes one board: the MCU, flash,
bootloader, links, steppers and their drivers, heaters, fans,
thermistors, inputs, headers and jumpers. It is used twice. The firmware
build generates its pin tables from it, and the host resolves config names
against it.

A hash ties the two uses together. The device reports the *build hash*
it was built with, which covers the board file, the chosen link and the
image's build options. The host computes the same hash from the config
at `connect` and refuses a mismatch ("Identifying an image" in
[chapter 11](11-build-system.md#identifying-an-image)).

The formats are in [`docs/config.md`](../config.md) and
[`docs/board-definition.md`](../board-definition.md).

## The machine state machine

Code: `crates/kiseki-machine/src/machine.rs` (`State`, `Machine`).

```mermaid
stateDiagram-v2
    [*] --> Disconnected
    Disconnected --> Connected: connect
    Connected --> Configured: configure
    Configured --> Ready: enable
    Ready --> Configured: disable
    Ready --> Faulted: any fault
    Faulted --> Ready: recover
    Faulted --> Shutdown: shutdown
    Shutdown --> [*]
```

The diagram shows the main path. A fault can also occur in `Connected`
and `Configured`. `recover` returns to `Ready` when every motor is still
enabled, which is the usual case because a fault leaves the drivers as
they were. It releases the motors and returns to `Configured` when any
motor was released, and to `Connected` when a driver lost its
configuration. `shutdown` is possible
from any state.

| transition | what happens |
|---|---|
| open links (`open_links`) | every device of the config is claimed first (one lock per device, below); serial ports are opened by path or by USB device id; on each CAN interface, discovery assigns node ids and matches the configured device ids |
| `connect` | every link goes behind one relay hub; each device is identified and described and checked against the config: device id, build hash, link kind, every used motor and input, queue depth, each stepper's driver; clocks are synchronised and the background clock service starts |
| `configure` | any motor left enabled by an earlier session is released; every driver with a register bus (TMC2209 on UART, TMC5160 on SPI) is configured and verified from the config, then marked configured on its device |
| `enable` | every configured motor is energised; the machine waits the settle time |
| `disable` | every motor is released; homing is lost, because released motors can be moved by hand |
| any fault | every reachable device is halted, heaters go to 0, homing is lost; the state becomes `Faulted(reason)`; drivers keep their enable state |
| `recover` | every device's fault is cleared, every motor's position re-read and every heater re-armed; the state returns to `Ready`, `Configured` or `Connected` as above; homing stays lost |
| `shutdown` | everything is halted and released; final |

Inputs, heaters, fans and the probe are also configured on the devices
during bring-up. If a bring-up fails after the first device has answered,
every device that was started is made safe before the error is returned:
halted, heaters off, motors released.

**One owner per device.** Every host open of a device first takes an
exclusive lock (`kiseki_link::owner`): a non-blocking `flock` on a lock
file per device node, USB identity, CAN interface and CAN id. The lock
files are in `$KISEKI_LOCK_DIR`, or `/run/lock/kiseki` for root, or
`$XDG_RUNTIME_DIR/kiseki`. All devices of a config are claimed before
any is opened. A second daemon or `ks-device` is refused before it sends
a byte. The kernel drops the lock when its owner exits, so no stale lock
is ever left behind. The daemon keeps the locks while it has no session,
so that a board stays its own between two attempts to connect. Only a
flash from the Setup page releases them: all of them, once the session has
ended, because `ks-fw` is another process and claims the board itself. The
bring-up after the flash takes them again, or a later retry if a device
named by `path=` is missing at that moment.

**Liveness.** Each device halts when its host-loss timer runs out
([chapter 3](03-wire-protocol.md)). The machine keeps the timer running
with the lifeline `kiseki/host/alive`, which its background clock
exchanges carry, and sends one at least every 250 ms during long waits.
Reads never restart the timer, so a monitoring tool cannot keep a dead
host's motors energised.

**Moves.** Moves and homing need `Ready`. A move refuses an unhomed axis
and a target outside the axis limits. The exception is a *force-move*
(`Machine::force_move`, G-code `FORCE_MOVE`): a relative X/Y/Z move,
homed or not, with no limit check, which unhomes every axis it moves. It
is how Z is brought down to the bed for the eddy calibration.
`Machine::force_move_stepper` (`FORCE_MOVE STEPPER= DISTANCE=`) moves one
motor by itself, at most `STEPPER_MOVE_MAX` where its axis has several.
`Machine::stepper_buzz` (`STEPPER_BUZZ STEPPER=`) moves any one motor 1 mm
there and back, five times. It is how the direction and the corner of each
Z motor are seen before Z is homed for the first time.

Toolhead velocity and acceleration can be lowered at run time for later
moves (`Machine::set_toolhead_limits`, G-code `SET_VELOCITY_LIMIT`), up
to the config's values. Homing, probing and every other move that the
machine makes by itself use the config's values.

**Refused or faulted.** Anything that can be decided before the first
segment is sent is a *refusal* (`MachineError::Refused`, `OutOfLimits`,
`NotHomed` and others): nothing was sent and the state is unchanged.
Anything that goes wrong after that is a *fault*: a device fault event, a
failed link, a device that stops answering, a position that does not
match the mirror. The policy is the simplest safe one: halt everything.

While `Faulted`, a timer releases the drivers after
`faulted-release-timeout` (10 minutes by default), so a machine left
faulted does not hold current forever.

### The machine's threads

A `Machine` runs these threads of its own:

| thread | does |
|---|---|
| `machine-motion` | the motion side of the print-time queue: planning, committing, streaming segments |
| `machine-service` | every 20 ms, when the machine lock is free and no run is streaming: services the devices (clock samples, thermal reports and control, device faults, lost links) and runs the faulted-release and idle timers |
| `kiseki-rxN`, `kiseki-txN` | the relay hub's reader and priority writer for link N ([chapter 8](08-triggered-stops.md)) |
| `kiseki-telemetry` | the telemetry sampler, unless telemetry is off ("Telemetry and the monitor" below) |

The machine's state is behind a `kiseki_time::Lock`. A long operation,
such as a homing, holds it and services the devices itself. Code that
must not wait for it (the daemon's publisher, the service thread) uses
`try_lock`. Heater duty is sent only while the motion and service
threads are alive ([chapter 7](07-thermal.md)).

## The print-time queue

Code: `crates/kiseki-machine/src/queue.rs`.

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

* The *command thread* (the caller: the daemon's command thread, a job)
  reads G-code and calls `queue_move`, `queue_dwell` and `queue_action`.
  These return at once unless too much is pending: 64 items or 250 ms of
  motion (`PENDING_AHEAD`).
* The *motion thread* keeps a *window* of moves, at most 1024 moves or
  2 s of planned motion (`MAX_PLANNED_AHEAD`), which it re-plans as moves
  arrive. A move is *committed* once it starts less than the *horizon*
  (250 ms) ahead of print time: its segments are generated and queued for
  sending. Later moves stay re-plannable.
* A *run* is one stream per motor on every device, from rest to rest,
  started at one host instant with a lead of 100 ms or more. Motors that
  do not move get hold segments, so every device stays in step.

**No underrun.** The window always ends at rest, and appending moves
only raises speed limits, so every committed prefix leads to rest. A
healthy host therefore only has to keep each device's queue fed. If
input pauses, the queued path runs out at rest and the streams end
cleanly; the next move starts a new run.

**Queued time.** The margin that matters is how much motion each device
still holds. The planner merges segments and sends them ahead of time.
Where a device's queue could not hold 100 ms of motion
(`QueueOptions::min_queue_time`) at the current segment density, it
lowers the path speed. `MotionStats` records the least queued motion per
device; `ks-printer exec --file --stats` and `ks batch --stats` print it
after a run.

**Flush points.** `wait_idle` (G-code `M400`), `home`, `move_to` and
`disable` wait for the queue to run out first.

**Print-time actions.** `queue_action(lead, f)` runs a closure on the
motion thread at the print time of its place in the queue. Heater and fan
commands in G-code (`M104`, `M140`, `M106`, `M107`) use it, so they take
effect at their point in the print, not when the line was read.

**Stops.** A fault drops everything queued. A requested stop
(`Machine::stop_motion`, used by job cancel) is not a fault. The motion
already committed still runs, the window is replaced by the shortest stop
along the queued path, and the machine stays `Ready` and homed. Actions
not yet fired are dropped with the motion. Because committed moves run
whole, a stop during a long, slow move can take a while. The emergency
stop, `Machine::halt`, is the one that halts at once.

**Cold extrusion.** A real machine refuses to extrude while the tool
heater is below its minimum extrusion temperature (`ExtrusionGuard`).
Simulated printers allow it.

## The clock model

Code: `crates/kiseki-host/src/clock.rs` (`ClockModel`, `TickExtender`).

Each clock exchange gives a send time, the device's tick and a receive
time. The midpoint is taken as the host time of the reading. A machine's
exchanges are its lifeline, `kiseki/host/alive`; a tool without a
session uses `kiseki/clock`
([chapter 3](03-wire-protocol.md#the-host-loss-timer)).

`ClockModel` fits `tick = offset + rate * t` by least squares. It keeps
the last 128 samples (`WINDOW`) and fits only the fastest of them, the 8
to 24 with the shortest round trips. A reply that waited for a USB poll
frame has a late midpoint, so slow samples are left out.

`uncertainty(at)` is a high-confidence bound on the model's error at a
given instant. It grows with the distance from the sampled interval,
which is why a triggered move takes extra samples after the trigger.
When the newest samples stop following the line of the older ones, for
example after a step in the rate, the model shrinks its window to the
recent samples and grows it back one sample at a time
(`ClockModel::trend_break`). On a link with much scatter chance can look
like such a step. If the scatter explains it and a restart gives no
clearly lower bound, the model keeps the window. For the next 24 samples
it then widens the bound by what the recent samples are off the line, and
`suspect` is true.

The model cannot see a constant asymmetry between the two directions of
a link. "Clock maintenance" in `docs/host-architecture.md` lists
everything the model rests on.

Device ticks are 32 bits on the wire and wrap, every 537 s at 8 MHz.
`TickExtender` widens them to 64 bits. After a long gap without samples
the model drops its old samples and starts over.

The machine samples every device's clock in the background. The queue
takes its samples asynchronously, so a slow link never delays feeding
another device.

## Print jobs

Code: `crates/kiseki-gcode/src/job.rs` (`Job`, `JobHandle`, `JobState`,
`JobStatus`).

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

* **Pause** stops reading lines. Queued motion runs to its end at rest,
  and heaters keep their targets. There is no park move or retract.
* **Cancel** stops motion along the path (`stop_motion`), turns heaters
  and unbound fans off, and leaves the machine `Ready` and homed.
* **Progress** distinguishes what has been read from what has executed.
  Markers queued as print-time actions report execution.

A job also takes console lines while it runs (`JobHandle::inject`; see
"Console lines during a print" below).

## The daemon

Code: `crates/kiseki-printer` (the core in `core.rs`, the sockets in
`server.rs`), `crates/kiseki-api` (the wire types),
`crates/kiseki-httpd` (HTTP and the WebSocket upgrade).

`ks-printer serve` wraps the layers above in a long-running process. It
owns one `Machine`, the console's `Interpreter` and the running `Job`,
and serves a JSON API to any number of clients. It adds no motion,
thermal or protocol behaviour of its own.

### The API

The API is one JSON message per line on a Unix socket (by default
`$XDG_RUNTIME_DIR/kiseki.sock`, mode 0600), and one message per text
frame on a WebSocket at `/api/ws` on the TCP port (by default
`0.0.0.0:8780`, every address of the host). The same port serves the web app's files, uploads and
the monitor feed.

```text
server, on connect:  {"type":"hello","api":0,"daemon":"0.1.0","printer":"trident",...}
request:             {"id":7,"method":"gcode.run","params":{"line":"G28 X"}}
response:            {"id":7,"result":{"output":["..."]}}
                     {"id":7,"error":{"code":"state","message":"printing","summary":"printing"}}
notification:        {"topic":"event","data":{...}}
```

`kiseki_api::METHODS` lists every method with its *class*, which says
how the daemon serves it (`kiseki_api::Class`):

| class | served by | examples |
|---|---|---|
| `read` | the intake, from the published state | `state.get`, `objects.get`, `files.list`, `log.get` |
| `queued` | the command thread, one at a time, in order for all clients | `gcode.run`, `machine.home`, `job.start`, `config.reload`, `heater.off_all` |
| `immediate` | the intake, at once, never behind the queue | `estop`, `job.pause`, `job.resume`, `job.cancel`, `machine.abort`, `queue.clear`, `files.delete` |
| `action` | the intake and the actions thread, apart from every G-code stream | `heater.set_target`, `fan.set`, `factors.set`, `gcode_offset.set` |

Notifications come on four topics: `event`, `console`, `job` and
`objects`. A new subscriber to `event` or `console` first receives the
kept log of that topic. Error codes are a closed set
(`kiseki_api::ErrorCode`) that clients branch on. Two errors say more in
`data`: a `conflict` has the file as it is now, and a `refused` that asks
for Z to be lifted off the bed first has `{"nozzle_on_bed":true}`, as has
the `event` of a job that failed on it. No check in the daemon refuses for
that now; the clients still handle it.

### Threads

```mermaid
flowchart LR
    C["clients"]:::host
    SRV["server threads<br/>(real time)"]:::host
    IN["intake"]:::host
    CMD["command"]:::host
    ACT["actions"]:::host
    FIL["files"]:::host
    J["journal writer"]:::host
    PUB["publisher"]:::host
    M["Machine"]:::host
    FEED["monitor feed"]:::host
    C -- "Unix socket,<br/>WebSocket" --> SRV
    SRV -- "inbox" --> IN
    IN -- "queue (64)" --> CMD
    IN -- "output actions" --> ACT
    IN -- "list, delete" --> FIL
    IN -- "estop: halt" --> M
    CMD --> M
    ACT --> M
    CMD -- "job record" --> J
    PUB -.->|try_status| M
    PUB -- "objects, events" --> SRV
    M -- "telemetry" --> FEED
    FEED --> SRV
```

The core (`core.rs`) takes time and blocks only through `kiseki-time`,
so the tests run it in virtual time. Its threads are:

| thread | does |
|---|---|
| `daemon-command` | Brings the session up, then runs everything that changes the machine, one command at a time: console lines, typed calls and the print job. Every blocking machine call happens here. |
| `daemon-intake` | Takes requests from the inbox. Answers reads, runs the immediate methods, hands actions to the actions thread, and puts the rest on the command queue. |
| `daemon-actions` | Applies output actions (`heater.set_target`, `fan.set`) one at a time. When none waits it answers `motion.position`, `motion.moves`, `motion.history` and `driver.reg.*`, most of which need the machine lock; those have a bound of their own per client, so they never cost an action its place. |
| `daemon-stream` | One while a plugin's sample stream is open: takes the samples, gives them their time and hands them to the bridge. |
| `daemon-publisher` | Every 250 ms and after every command: one look at the machine if its lock is free, the object model and the state document rebuilt, events derived, each subscriber's delta sent. |
| `daemon-files` | Lists and deletes files, so that directory I/O never sits in front of an emergency stop. |
| `daemon-journal` | Writes the job journal to disk. |
| `daemon-ext` | One per plugin whose program the daemon runs: the supervisor, which is also the bridge to the process ("Sessions and extension hosts" below). On a real clock `daemon-ext-read` reads the host beside it. |

The rest of the process runs in real time, outside any virtual world:

| thread | does |
|---|---|
| `api-unix`, `api-http` | accept connections on the Unix socket and the TCP port |
| `api-unix-conn`, `api-unix-write` | read and write one Unix-socket connection |
| `api-http-conn` | one HTTP request or WebSocket connection, uploads included |
| `api-tokens` | watches the token file ("Access control" below) |
| `monitor-feed` | keeps the telemetry history and fans records out to monitor clients |
| `signals` | turns signals into requests |
| `fatal-watch` | halts the machine and exits when any thread of the process fails |

The server's threads never touch the machine. They push requests into the
intake's inbox, and the core hands them messages through each
connection's bounded outbox, which never blocks the core. A newer
`objects` delta is merged into one still queued, and a client more than
1 MiB behind is disconnected. At most 64 connections are served at once.

### Commands and the queue

Everything that changes the machine runs on the command thread, one
command at a time, so all clients share one modal G-code state. The queue
holds 64 commands; one more is refused `busy`. A print job occupies the
command thread until it ends, and other queued commands are refused
meanwhile.

`machine.abort` ends the running console command without setting the
emergency-stop latch. It is refused while a job starts, prints or is
paused: `job.cancel` ends a job. A `job.start` that still waits behind the
command is dropped with it. `queue.clear` drops the commands that are
waiting. `machine.skip_dwell` ends a dwell being
waited out and touches nothing else.

### Sessions and extension hosts

Code: `core_ext.rs`, `core_host.rs` and `core_stage.rs` in `kiseki-printer`, `plugin.rs` in `kiseki-gcode`,
the wire types in `kiseki_api::ext`. What a plugin cannot do yet is in
[`docs/proposals/plugin-interface-proposal.md`](../proposals/plugin-interface-proposal.md),
and extensions in Python in
[`docs/proposals/extensions-proposal.md`](../proposals/extensions-proposal.md).

A *session* lends the command thread to one client. `session.open` waits
in the queue as any command does. From its turn until its end, the thread
runs that client's `session.call`s and nothing else, so at most one
session is ever open. A call is answered when it is *accepted*: a move
when it is in the motion queue. A client that waits for each answer
therefore still gets one continuous run through the lookahead, and the
answer is its backpressure. `idle`, `home` and G-code that waits (`M400`,
`M109`) are answered when they have finished. `motion.position` gives both
ends of the queue: where it ends and where the toolhead is.

A client that is slow to send the next move gets a planned stop, because
the queue always ends at rest.

A refused call also cancels the calls received before its answer went out,
as a file or a batch stops at its first error. The intake numbers what it
receives, and the session remembers the last number at the refusal.

A session also ends early, on `machine.abort`, when its client leaves or
is silent, on an emergency stop, and at shutdown. Calls that wait are then
answered `cancelled` and later ones refused. Except after an emergency
stop, the motion ends in a planned stop and the machine stays ready. For
that, `machine.abort` does not raise the machine's abort flag while a
session has only moves queued: the flag would fault a machine in motion.
While an operation of the session waits on the machine (a homing, a heat
wait, a macro) the flag is raised, and does what it does to a console
command.

So that the stop comes soon, the session loop never blocks inside the
motion queue. It queues an arc chord by chord, and a move that feeds
filament in pieces of about 1 s under the limits in force, and looks for a
stop between them.

*Silent* means that for `SILENT_MAX` (300 s) no operation ran or waited,
no motion was queued, and the client sent nothing. A host that gave a
timer in its last yield is waiting, not silent. A host's yields alone do
not count as sending something, because a host whose command was lost
still yields. The rule misses a lost command when anything else in the host
has a timer or sends requests; cancel, abort and `estop` always work.

A client that has sent `session.close`, and a host that has answered its
command, has ended the session itself. If it then goes away, the motion
runs out and the heaters keep their targets. To keep that order, a host's
end goes through the intake behind the host's last messages.

What was queued before a plugin command runs out before its session opens,
in a job too, so breaking the session off drops nothing that is not its
own.

**Driver registers and motor events** (`core_driver.rs`).
`driver.reg.read` and `driver.reg.write` run on the actions thread as
`motion.position` does, because a session holds the command thread. The
machine decides which registers and that nothing moves
([host-architecture.md](../host-architecture.md#driver-registers)); the
daemon decides whose turn it is (`driver::turn`):

- in a job, only the client whose plugin command the job runs, and nobody
  while the job is paused;
- with a session open, only its owner, once it has no call left to run;
- otherwise anybody.

A plugin needs `driver-registers` to read and `driver-write` to write;
neither includes the other.

The publisher takes the machine's motor events with each look at the
machine and sends them on the `event` topic with the field `motors`, after
the state that goes with them. `ks-moonraker` leaves them out of the
console. `steppers.<name>.reference_epoch` changes with every one of
them, so a client that follows the state alone misses nothing. Several
threads look at the machine; they put its events into one queue under the
machine lock, and each sends only what was taken before its own look, so
the events go out in the machine's order (`driver::MotorQueue`). The
release at a session's end is sent too. Each event is an entry of the
bounded event log, so many homings and enables push older entries out
sooner. Each session starts its epochs 2^32 above the last one's
(`MachineOptions::epochs_above`); a new daemon starts from the first
again.

**Heaters and fans** (`outputs.rs` in `kiseki-gcode`). `M104` and `M106`
are queued with the motion, and a planned stop drops the ones that have
not run. The session therefore queues a marker behind each. At its end, a
value whose marker never ran is applied if it is lower than the present
one, and never if it is higher. If nobody drives the session any more
(its host died or hung, its client left, or either is silent), every
heater the session raised that still has the session's target is turned
off, unless another client has set it since, be it to the same target.
This includes targets the client set with `heater.set_target` while
its session was open. If a person aborts and the client is gone as well,
the heaters go off. A session inside a job leaves this to the job, which
turns every heater off when it fails.

The interpreter's `G90`/`G91` and `M82`/`M83` are saved when a session
starts and set back on every end, as for a macro.

**A plugin's command** runs in a session that the daemon opens for it on
the plugin's extension host. `kiseki_gcode::plugin` has the two sides of
this: `PluginHost`, which the daemon implements, and `PluginSession`, the
session as the thread that runs it sees it. Outside a job,
`Interpreter::run_session` drives it. In a job the runner's own loop does,
and serves pause, cancel and console lines between operations. A command
that fails in a job fails the job. A session cannot start another plugin
command.

**A command with `during-job`** promises not to move anything, and runs
beside the motion (`Still` in `kiseki_gcode::plugin`). Nothing is drained
before it. The daemon enforces the promise (`kept_still`): while the command
runs, the host may read (its data directory included), call `estop` and set
controls of its stages and fields of its object. A `session.call` and
`stream.open` are refused `forbidden`. Any other call is refused `busy`,
because it may come from the plugin's own loop, which tries again.

The job's thread waits for the answer and feeds no motion meanwhile. So that
no number of commands stops the motion, the wait has a limit (`Patience`),
the start of the plugin included:

- `QueueHealth::spare` is the time until the motion would slow down for the
  lack of a next move: up to the move in which the stop at the end of the plan
  begins (`final_stop`). A command may take all of it but 0.1 s, 1 s at most.
  It is measured anew for each command, so all of them together take no more
  than there is. With less than 20 ms to wait a command is skipped without
  being called.
- After a command that ran out of time the next ones are skipped in the same
  way until `spare` is 0.5 s, or the next run of motion is being gathered.
- Before the motion begins there is a budget of 0.1 s for each run, on which
  the commands draw by the time that they take. A standstill fills it. The moves
  wait for the command meanwhile
  (`Machine::motion_follows`), because a run begun with what is there is planned to
  its stop. In a job whose config has such a command a run begins with
  0.2 s more in hand (`Machine::begin_motion_with`).
- With nothing in motion the limit is 5 s for each. Outside a job there is
  none, only the watch for a hung host.

When the time is over the session is broken off. The host may still be at work
then, so it owes an answer (`Sessions::owed`). Until that comes everything
that it asks for except reading and `estop` is refused `cancelled`, and in a
job another such command of the plugin is skipped at once. `stage.set`
asks again under the machine lock (`may_set`), so a command is either given up
or has set its control, never both unnoticed. The client crate returns
`Error::Cancelled`.

A host must answer every `ext.invoke`, also one that was cancelled. The debt
of one that does not ends when it shows that it has gone on: it answers a
later command, or makes a `session.call` in one. The event log then says
that it never answered. What it asked for until then was refused. Outside a
job such a plugin is called although it owes an answer, so it is never locked
out. In a job it is not called: until it has answered, what it asks for cannot
be told from what the command that was given up still asks for, and a yield
does not show that this command is over. So its lines are skipped, in later jobs too,
and after 10 s (`OWED_LONG`) the event log says once what to do.

In a file and in a console macro a command that was not answered is skipped
and counted (`Skipped`). The event log gets the first one, then a number at
intervals that start at 1 min and double, and the count of each command at the
end of the job. A typed console line fails instead. An error that the plugin
returns fails the line. Sessions of these commands make no log entries of
their own, because a print may have thousands. The controls that such a
command sets in a file hold from the first move after its line
(`Still::in_order`). From the console they hold at once.

**An extension host** is the process that serves one plugin. The daemon
sees its connection as a `HostIo`, which carries whole messages and says
nothing about the process or its language. A bridge thread speaks the host protocol: `ext.hello`,
`ext.yield` and `ext.log` from the host, `ext.invoke`, `ext.cancel` and
`ext.tick` to it. The host is an ordinary client of the API besides, held
to the `needs` of its manifest: another call is refused `forbidden`. The
table `ACCESS` in `core_ext.rs` lists every method, and does not compile
when a method is missing. `line_access` does the same for a line of G-code
that has the effect of another word.

**The process** (`core_host.rs`). `DaemonOptions::run_plugins`, which
`ks-printer` sets, gives every plugin with an `extension exec=` a
*supervisor*: a thread that starts the program, runs the bridge, sees the
process off and starts it again. A test that leaves the option out passes
a connection to `DaemonHandle::attach_host` instead.

- The program runs in the plugin's directory, with the daemon's
  environment and in a process group of its own. Its standard input is one
  end of a socket pair. No address leads to that socket, so no other
  process can take the plugin's place, and a host that says hello under
  another plugin's name is refused. Every other descriptor of the daemon is
  closed in it. The daemon must therefore open every file and socket
  close-on-exec in the same system call, because a supervisor can start a
  program at any moment. The standard library does so. A test looks at all
  descriptors of a running daemon.
- A message is a *frame*: one byte for its kind (0 text, 1 binary), its
  length in four bytes, low byte first, then the message. The daemon reads
  the length first and ends a host whose message would be larger than
  1 MiB.
- What the program prints on standard output and standard error becomes
  events of the log, "plugin NAME prints: ...". These and its `ext.log`
  entries share one budget, 100 at once and one per second after that,
  because the log keeps only 500 events.
- To end a host the daemon closes the connection. The program has 1 s to
  exit, then its process group gets SIGTERM, and SIGKILL 1 s later. A hung
  one gets SIGKILL at once. The group is killed in every case, and with it
  every program the host started that has not left the group.
- A host that ends unasked has crashed, whatever its exit status, and so
  has one that could not be started. The supervisor waits 1 s, 2 s, 4 s and
  8 s and starts it again. After the fifth crash within 10 minutes it gives
  up, until `ext.restart` or a `config.reload`.
- `ext.restart {plugin}` runs on the intake. It is refused while the host
  has a session, because it would break off the motion.
- A `config.reload` stops the hosts whose plugin changed or is gone and
  starts the new ones. The new host of a changed plugin waits until the old
  process is gone.
- At a shutdown the bridges end before the machine closes, and the
  processes are waited for after it. A daemon that is killed closes its
  connections with it, and a host exits on that. Nobody kills its group
  then: what it started is its own to end.
- A plugin command that finds its host starting waits for it, up to 5 s
  (`await_start`). An abort, a cancelled job and an emergency stop end the
  wait.
- On a real clock the bridge notices at once that a process has died. In a
  virtual world nothing reads a host that has yielded, so the publisher
  looks at the processes every time it runs.

`ext.hosts` in the state document and `daemon.ext_hosts` in the object
model give each host's `state` (`starting`, `ready`, `restarting` or
`failed`), `pid`, `restarts` and `last_error`.

**Motion stages** (`core_stage.rs`). What a stage is and how the machine
runs it: [`docs/host-architecture.md`](../host-architecture.md)
"Motor-offset stages". The crate `kiseki-stage` has the library's side, the
C ABI, and behind its feature `load` the loader.

- The supervisor loads a plugin's libraries each time before it starts the
  process, so a restart takes a new build of both. An unchanged
  `config.reload` loads nothing. A failure is an event and the stage's
  `error`, never a failed config.
- A library is loaded from a private copy of its file in memory. Writing
  over the file therefore cannot change code that runs, and a new build at
  the same path is a new library, loaded beside the old one. A library is
  never unloaded, so an instance can use it for as long as it lives. A
  file that has not changed is not loaded again, also when it was refused.
  The loader's lock is held while a library's constructors run; the
  dynamic linker's own lock would hold up the others in any case.
- `stage.configure`, `stage.clear` and `stage.set` are answered on the
  thread that reads the host, because during a job the command thread waits
  for the very command that calls them. They may wait for the machine lock,
  so the intake never runs them. Of any other client it answers
  `stage.configure` and `stage.set` with `forbidden`, and hands
  `stage.clear` to the actions thread (`clear_for_client`): the printer's
  owner can take off a stage whose plugin is gone. The stage's own drop
  then runs on that thread, and one that does not return holds up
  `heater.set_target` and `fan.set`, not `estop`. The time they take does
  not count towards the watch for a hung host.
- `stage.configure` announces the length of its parameters in
  `params_len`. With more than 0, the next message of the host must be one
  binary frame of that length. Any other message fails the call. It is the
  only binary message there is.
- The machine keeps one stage per motor and the name of its owner,
  `plugin/stage`. A stage outlives the process that configured it. It goes
  with the machine: at `session.reconnect` and at a `config.reload` that
  changes something.
- A call can still be at work when its process has been replaced: the
  bridge waits 2 s for its reader, and a stage's `create` has no limit. Each
  of the three calls therefore asks, under the machine lock and right
  before the change, whether its connection is still open, and is refused if
  not. The supervisor closes the connection before it starts the next
  process, so an old call never replaces what the new process configured.
- A stage is made for one position reference of its motor. The daemon takes
  the motor's `reference_epoch` before `create`, compares it with the one
  the plugin gave, if any, and the machine compares it again under its lock
  right before the install. The machine leaves that out for a stage that
  does not use the position: a change during the checks matters no more than
  one after them. The daemon learns that only from the instance, so a number
  that the plugin gave is compared for every stage.
- The tag of a `stage.configure` lies with the instance in the machine
  (`OffsetCaller::tag`), so it is there as long as the instance is and says
  nothing of the plugin's current process.
- The machine also keeps, per motor, which owner's stage was there and who
  took it off (`OffsetGone`), changed under the same lock as the stage. At
  the end of a session the daemon takes this over (`stages_gone`) and gives
  it to the next machine before that is visible, so a plugin never sees a
  machine that has forgotten a client's `stage.clear`.
- The machine queues an event when a stage goes on a motor, is taken off,
  or stops being applied. The daemon logs them in that order
  (`publish_events`). A change that takes off no applied stage makes none.
- The object `ext.<plugin>` exists for a plugin that declares stages, and
  is built from the manifest, the loaded libraries and the machine's status.
  Configure and clear refresh it before they answer. The segment rate that
  a motor has to spare for stages is `steppers.<name>.stage_segment_rate`,
  and the largest `max_rate` it accepts is `steppers.<name>.stage_max_rate`.
  `max_velocity` and `max_accel` beside it are the most that the config lets a
  move ask of the motor.

**The client crate** `kiseki-ext` is the host's side for a program in Rust:
the frames, the yields, sessions, cancelling, daemon time and typed calls,
on one thread. A second thread only reads the socket. When the daemon has
gone, it ends a program that has not exited within 2 s, with its process
group. A program that exits in time kills the rest of its group when it
drops its `Printer`. A program in another language must see to both itself.

**Waiting for oneself.** A host is one thread that waits for its answers,
so it must never wait for something that waits for it. Three rules in the
daemon see to that, in any language:

- While a host has a session, its own calls to the command queue are
  refused `busy`, `session.open` included (`waits_for_itself`).
- When a session of a host begins, what the host had in the queue before is
  taken out and answered `busy` (`give_back`).
- A host's own `gcode.run` that calls a command of the same plugin fails.
  A host that sends it without waiting for the answer is refused as well.

**Print times of moves.** While an operation of a session runs, everything
it queues carries one handle, a macro's moves included
(`Machine::moves_begin`, `move_log.rs`). The motion thread notes the times
of each piece when it commits it, because its speeds are final then.
`session.call` answers with the handle, and `motion.moves` with the times.
What a stop drops is never committed: once the queue is empty, such a move
counts as cut short.

**Positions at past times.** `motion.history` takes times on the same clock
and answers with the toolhead and every motor
([host-architecture.md](../host-architecture.md#motion-history)). It never
waits for the machine: a time that is not known yet is `pending`, and the
client asks again. `Printer::positions_at` does that for a plugin.

**Streams.** `stream.open` and `stream.close` (`core_stream.rs`) run on the
command thread, in order with the session's operations. That thread is then
the only one that may move the machine, and only with plain moves
(`accel_live.rs`, `Inner::stream_allows`). What else happens while a stream
is open:

| event | result |
|---|---|
| a move, an arc or a dwell of the session | runs |
| homing, probing, bed mesh, Z tilt, turning the motors on or off, a measurement or recording, `SET_TMC_FIELD`, `driver.reg.*`, `stage.configure` | refused; the stream goes on |
| a queued command of another client | waits for the end of the session, as always |
| a heater or fan set, `stage.set`, `stage.clear` at rest | works |
| a job | refused, because a session is open; `stream.open` is refused in a job's session |
| the session ends, is aborted or cancelled, or its host dies | the stream is ended before the next command runs |
| a fault or an emergency stop | the motion stops as always; the stream ends with the session |
| the time limit, or a sensor that fails | the stream ends, the session goes on |

On CAN a stream may take a quarter of the bus (`KNOWN_CAN_SHARE`). Above that
the answers to the clock requests wait behind the batches, the clock model
gets worse than motion allows, and the next moves would fault the machine.

A thread of the stream takes the samples every 50 ms, gives them their print
time and puts them into the *lane* of the host's bridge. The lane holds
256 KiB. A batch that does not fit is dropped and counted. The bridge sends
from the lane only when no other message waits and no tick is due, and only
while fewer than 48 KiB of samples are on their way to a host that has not
yielded since. The connection holds more than that, so a reply, a tick or a
cancel is never blocked by samples.

The times come from a fit over the last 4, 2 or 1 s, whichever has the
least error (`accel_fit.rs` of `kiseki-host`). Every read of the chip bounds
the line of its sample times from both sides: the newest sample it returned
was ready, and the one after the last in the buffer was not. The fit is the
middle of all lines within those bounds, and its error the distance to the
outermost. A read that spans an overflow is left out, and the fit begins anew
after it.

`accel.record` and `resonance.measure` have the whole stream before they fit
(`AccelStream::times`). They fit the seconds around a knot in every second and
go straight from knot to knot, because a chip's rate can wander, by 400 ppm
within 2 s on a LIS2DW12. One line over the whole stream is not used even
where it seems to fit: close to the nominal rate the reads leave so much open
that they do not show a drift. The fit runs without the machine's lock. Device ticks become host time by the clock model as it was
when the samples came (`ClockTrack`), or a later one whose window still holds
that moment and knows it better. A model run back beyond its window would be
far off. The motion is judged by the model of its moment, as the queue timed
it, and only on the devices that move X or Y.

The stream's stop is sent without waiting for the answer, since the machine
is locked meanwhile and the moves need it.

A batch is a binary message: the stream's number and the batch's as `u64`,
then rows of `f64`, all little-endian. The columns are in the answer to
`stream.open`. A batch without rows is the last. The answer to
`stream.close` may overtake it.

How a host shares time with the daemon:

A host works until nothing is ready and then *yields*. In a virtual world
the bridge reads the host while it holds the world's run token, so time
stands still until the yield. The host's work takes no virtual time, and a
test with a host is as repeatable as one without. On a real clock the
yields tell a host that waits from one that hangs. A host that works for
10 s in a session, or for 60 s outside one, counts as hung. The time runs
from the first message it has not yielded after. A host that was already at
work when its session began keeps the 60 s, or has 10 s from the beginning
of the session if that is later (`HostLimits::deadline`). When the session
has waited 10 s for it, the event log says so once. In a virtual world
the limit is always 10 s of real time. The thread that reads the
host keeps this watch and closes the connection, because the bridge itself
can be stuck sending to a host that does not read. In a virtual world the
send has a limit of its own, the same 10 s of real time. A hung host and one that exits end the same way:
its session is broken off as above, and the plugin's commands fail until
another host takes its place.

### The emergency stop

`estop` is served on the intake and never waits for the queue. In order,
it:

1. sets the *latch* before anything that can wait;
2. closes an open eddy calibration session;
3. refuses every queued command, each with its own answer;
4. calls `Machine::halt`: heaters off, every device halted, the machine
   `Faulted`, motors kept enabled;
5. ends an open session and answers its calls `cancelled`.

The latch stays set until a `machine.recover` requested after the stop
has succeeded. While it is set, nothing but `machine.recover` is queued,
the machine refuses every other recover (an `M999` in a job file, say),
and a machine that appears at bring-up is halted at once. The latch is
kept on disk (`estop-latched` in the printer's state directory), so it
spans restarts. SIGUSR1 is an emergency stop too, and so is a press of a
button (`emergency-stop`): its device stops itself, the machine faults and
halts the others (`emergency_stop.rs`), and the stop notice brings the
latch to the intake.

So is the G-code `M112`, in one of two ways. A `gcode.run` with that line
(`Call::is_estop`) is taken by the intake as an `estop`, before any check
that queues, injects or refuses a line. An `M112` that an interpreter
reaches, in a file, a macro, a batch or a session, calls
`Machine::emergency_stop`: it tells the daemon, which put a notice there at
bring-up (`Machine::set_stop_notice`), and halts the machine itself. The
notice goes through the inbox, and the intake does the rest of the stop,
the latch included.

### Console lines during a print

While a job runs, the command thread is inside `Job::run`, so a
`gcode.run` request cannot use the queue. The intake hands the line to the
job's console inbox (`JobHandle::inject`). The runner executes waiting
lines whenever it looks at its flags: between file lines, macro steps and
arc chords, and while pausing, paused or waiting for a heater.

An allow-list decides what such a line may do (`console_command` in
`job.rs`): heater and fan changes, which take effect at once instead of
at their print time; reports; the speed and flow factors; LEDs; the live
G-code offset; and excluding an object. A heater target below the
extrusion minimum is refused while the job prints. Anything that moves,
changes modal state or waits is refused.

### Typed methods for the panels

A few methods exist for the web app's panels, and for `ks`, and act
outside every G-code stream. What decides is how a request arrives. A
G-code line, from the console, a batch, a macro or a file, stays in its
stream in order, so `SET_FAN_SPEED` after `M109` waits for the heater. A
typed call acts at once, whatever the streams do. A target that a stream
has already queued still applies when its print time comes, also after an
action.

**Calibration results.** `heater.calibrate` saves its result in the saved
data and puts it in force; `resonance.measure` only measures.
`heater.last` and `resonance.last` return the latest run per heater or
axis, `resonance.last` with the measured response when that run gave no
result, and `resonance.data` the samples of an axis's latest sweep; the
daemon keeps them until the machine goes away. `heater.apply`
(the standard or the aggressive PID gains) and `resonance.apply` (a shaper
of the result) save and use what they are given. Both refuse when the
latest run gave no result (`resonance.apply` with a shaper named takes an
older result) and while a job prints or is paused, and
`heater.apply` also while its heater is on. After each of them the
command thread copies the machine's controls and shapers into the config
it holds, so a reconnect starts with them and `config.reload` finds the
config unchanged. Under `--sim` the loader does not read the file they
were saved to, so a reload drops them.

**Output actions.** `heater.set_target` and `fan.set` are refused at the
intake by state, from the published state alone, never the machine lock:
when the stop latch is set, when the machine is faulted, and in any state
but idle, printing or paused. The intake then checks the name and the
range against the config and hands the action to the actions thread,
together with the stop and recover counters as they are now. The actions
thread calls `Machine::set_temperature_action` or `set_fan_action`.
Under one hold of the machine lock, these check, in order:

1. the limits;
2. that no stop or recover has come since the intake took the action;
3. the machine's thermal state;
4. that no calibration drives the heater or records with the fan;
5. while a job prints or another command runs, that the target does not
   go from at or above the heater's extrusion minimum to below it.

Only then do they set the output. An emergency stop, `machine.recover`,
`session.reconnect`, `config.reload`, the start of a flash and the
daemon's shutdown drop every action taken before them. `machine.abort`,
`job.cancel` and `heater.off_all` drop only those that raise a heater.
The check for a stop comes first among the state checks so that an
overtaken action is answered as dropped (`cancelled`), whatever state the
stop left.

Each of these three advances its counter on the intake before it acts.
Where it turns the heaters off, it does so later and under the machine
lock, so a raise that still saw the old counter came before that and is
turned off by it. `job.cancel` always turns them off, and
`heater.off_all` does when its turn in the queue comes. `machine.abort`
does so only when it ends a heat wait or faults the machine. A heater
calibration that it ends leaves its own heater off. After any other abort
the heaters keep their targets, and so does a raise that was applied just
before it: a session with only moves queued, a dwell, a resonance
measurement, an accelerometer recording, a load cell reading.

An action waits while an operation holds the machine lock. Homing,
probing, Z tilt, a bed mesh and the eddy sweeps hold it from start to
end. Heat waits, dwells, printing, heater calibration and resonance
measurements let go of it in between. At most 16 actions wait; one more
is refused `busy`.

The intake takes the machine lock only for `estop`, whose halt ends the
operation that holds it and goes ahead of every other caller. No thread
waits for the machine lock while it holds one of the daemon's own locks.
Otherwise an emergency stop could wait behind a homing (`intake` in
`core.rs` has the rule in full).

Each action writes a `console` entry (`fan.set part 0.50`) and, when it
changed something, an `info` event.

**Cells.** `factors.set` (speed and flow, percent, 1 to 1000) and
`gcode_offset.set` and `gcode_offset.adjust` write the session's shared
cells directly on the intake, in every state. The interpreter of the
console or the job reads them at its next planned move. Moves already
planned keep the old value. An arc takes a new factor from its next chord,
but keeps the offset it started with, since a change of offset would bend
it. A job sets both factors to 100 % at its start and its end; the offset
stays.

**`machine.jog`** is queued. On the command thread it adds the distances
to the queued pose and makes one `Machine::queue_move`, which refuses an
unhomed axis, a target outside the limits and a cold extrusion. It then
waits for the move to finish. It bypasses the console interpreter, so the
console's `G90`/`G91`, its E position and its offsets are untouched, and
no G-code offset applies.

**`heater.off_all`** is a convenience, not a safety stop; `estop` is the
safety stop. It is queued, so heater changes queued before it run first.
The intake accepts it only while the printer is idle: a machine in
`Connected`, `Configured` or `Ready`, no job, no latch, no eddy session,
and nothing running on the command thread. The command thread checks
again, since a command queued before it may have changed things. If the
printer is still idle, it turns every heater off
(`Machine::turn_off_heaters`). If not, it faults the machine with the
reason, which turns every heater off as every fault does.

### The object model

Everything the daemon publishes is an *object model*: one object per
configured thing (`heaters.bed`, `fans.part`, `toolheads.t0`, ...) and
singletons (`daemon`, `machine`, `motion`, `toolhead`, `job`, `factors`,
...). Each object is of a *kind* with a fixed set of fields. The kinds are
structs in `kiseki_api::objects`; the publisher builds the model from its
look at the machine with one builder per kind (`kiseki-printer`,
`model.rs`).

* `objects.get` reads any subset by id and field path.
* `objects.subscribe` sends the full values once, then per connection
  only what changed, on the topic `objects`. A delta caused by a command
  is queued before the answer to that command.
* `objects.schema` describes every field with its type, unit and class,
  derived from the Rust types with `schemars`.
* `state.get` answers the typed *state document*, a view of the model
  (`Model::state_doc`).

Each field has a class (`FieldClass`). A `diagnostic` field never causes
a delta by itself; it travels when something else changed. A `macro-only`
field, such as `toolhead.position`, needs the running interpreter, which
the publisher cannot read. It is `null` in the API and has its value in a
macro.

**Names.** An id is the collection and the config name joined by one `.`.
Collections are plural, singletons a bare word, so the first word of a
name decides how the rest is read. A config name may therefore not contain
a `.`, a `"` or a control character, nor `:` and `@`, which references in
the config use (`name_arg` in `kiseki-kdl`). Axes are named members (`.x`),
never array positions. An object refers to another by its id and never
contains it. A plugin's object is `ext.<plugin>`.

Macros read the same model: `printer.<id>.<field>` is the field of that
name, with the same meaning and type. Every single value of every object
can be read, but not a list or a whole structure. A field that is `null`
is an error in a macro. The macro compiler checks names against the same
schema, and the values come from the same builders.

There is one exception. `printer.homed.<axis>` is short for
`printer.toolhead.homed.<axis>`, and `all`, `xy`, `xz` and `yz` beside the
axes are computed for macros only (`homed_derived` in `kiseki-config`). A
new exception needs a reason other than avoiding a rename, and belongs in
this section.

**Subscriptions.** A connection has one selection, and a new
`objects.subscribe` replaces it. An unknown id or field is refused, so a
typing error is never a silent empty subscription. `"*"` selects every
object. A connection gets a delta at most every 250 ms, or its own longer
`min_interval_s`, except that a change of the daemon's summary, the
machine's state or the job's state goes out at once. Every delta has a
larger `seq` than the one before. After a lost connection the client
subscribes again and gets full values; there is no resuming. The
`generation` changes when the set of objects does, which only a config
reload can cause, and the delta then lists what was `added` and
`removed`.

The web app (`web/src/lib/api/objects.ts`) and `ks`
(`kiseki_api::objects::Mirror`) keep a copy from the subscribe answer and
the deltas. `ks status` prints the state document built from its copy.

**Toolheads.** Each configured toolhead is `toolheads.t<n>`, `n` its
tool number (`tool=`), and `toolheads.t0` exists on every printer. On a
printer with no toolhead it is a member with nothing configured (`name`
and every relation `null`) that is active and carries the machine's
position and homed flags. On one whose toolhead has another number it is
an empty member that is not active: `name`, every relation and
`live_position` `null`, `homed` all false (`model.rs` `toolhead`). A
toolhead carries its config `name`, its `tool`, and its parts by id:
`heater`, `part_fan` and `extruder_steppers` (`steppers.<name>`), all
from the config's `toolhead` node (`model.rs` `toolheads`), never from a
heater or fan name. The view `toolhead` is the active one (the machine's
`Machine::active_toolhead`, the first configured toolhead). Clients find
the hotend and the part fan through these relations: `ks-moonraker`'s
`extruder` objects (`view.rs`), the web's heater colours and presets
(`toolheadHeaters` in `status.ts`), the TUI's (`panel::tool_heaters`)
and the GUI's (`Extra::hotend`). The model publishes each heater's
`kind` (`heaters.<name>.kind`). The web interface takes a heater's role
from it; the TUI and the GUI still tell the bed and the chamber by name
(`bed`, `plate`, `chamber`, `enclosure`).

**What the printer can do.** The singleton `capabilities` has one field
per machine-wide procedure that a valid config can lack: `probe`,
`bed_mesh`, `z_tilt`, `quad_gantry_level`, `eddy_calibration`,
`resonance_x` and `resonance_y`. Each is `{available, reason}`, and
`null` while the config does not load. Readiness (homed, calibrated,
faulted) is not a capability.

Each capability comes from one function of `kiseki_config::capabilities`
(`PrinterConfig::capabilities` calls them all). The machine's refusal of
the procedure calls the same function for its config check
(`Inner::bed_probe`, `z_tilt_cfg`, `quad_gantry_level`,
`mesh_calibrate`, `resonance_plan`, `eddy_probe_ref`), so `reason` is
the text of the refusal. Each such check comes before the procedure's
check that the axes are homed.

The facts beside it are static fields of the objects:

| field | values |
|---|---|
| `config.axes.<x/y/z>.homing` | `switch`, `sensorless`, `eddy`, `load_cell`; `null` without homing |
| `heaters.<name>.kind` | `bed`, `hotend`, `chamber`, `other` |
| `steppers.<name>.driver` | `tmc2209`, `tmc5160`; `null` for a driver Kiseki does not set up |
| `steppers.<name>`, motor | `microsteps`, `steps_per_mm`, `direction` (-1 with `invert-direction`), `max_velocity` and `max_accel` in microsteps (`null` for an extruder's) |
| `steppers.<name>`, driver | `mscnt_step`, `interpolate`, `chopper`, `run_current`, `sense_ohm`; `null` without a `driver` |
| `toolheads.t<n>.firmware_retraction` | its extruder has `retraction` |
| `probes.<name>` | `kind`, `offset.x`, `offset.y`, `z_endstop` |
| `accelerometers.<name>` | `device`, `chip`, and the `axes` that `resonance-test` measures with it |

`probes.<name>.last` beside them is live: the last single measurement
(`PROBE`, `probe.at`) as `x`, `y`, `z`, `spread`, `samples` and `method`
(`scan` for an eddy probe, `tap` for the nozzle on the bed under one, `touch`
for a switch or a load cell), or `null`.
It comes from `Status::last_probe`, which `Machine::probe` clears when it
starts and sets when it succeeds. `Inner::reference_lost` clears it with
Z's reference. Only the probe Z homes against has one, since no other
measures.

The bed probes are listed by `capabilities::probes`: the eddy probe, the
load cell Z homes against, and a switch Z homes against when it can
probe. The switch has no name in the config, so its id is `probes.z`; config
load refuses the name `z` for any node but the axis, so nothing else can
take it. An eddy probe is listed whenever it is configured, also when Z
homing keeps it from probing: a client gates probing on
`capabilities.probe`, never on the listing.

`available` means that the config allows the procedure, not that it will
run. Some refusals depend on the config and are no capability: the
resonance sweep's frequency band, travel and stream limits, and the
saved-data check of `eddy.start`. `resonance.check` and
`resonance.measure` called with `accel` measure with that sensor
whatever `resonance-test` says; `resonance_x` and `resonance_y` cover
the call without it.

A capability is added when a front end offers a machine-wide procedure
that a valid config can lack and no single field elsewhere answers it.
A fact about one configured thing is a static field of its object.

The front ends offer a control by its capability and show `reason` for
one they do not offer. A client treats a missing `capabilities` object
or a `null` field as "offer it": only `available: false` takes a control
away. No client gates the emergency stop, an abort or "home all".

The publisher never waits for the machine lock (`Machine::try_status`).
During a long operation such as a homing approach the model still
advances, and `machine.age_s` gives the age of its machine part.

### Diagnostics

The `diagnostics` object (`kiseki_api::Diagnostics`) carries per-device
link and clock figures, per-heater and per-motor figures, background
clock samples, the toolhead in the motor frame, the mesh correction
where the toolhead stands, and under `--sim` the simulator's own
figures. Its fields are all of the class `diagnostic`, so they are
refreshed with every look at the machine but never send a delta on their
own.

The event log (`log.get`, and the `event` topic) keeps the last 500
events. Deeper figures, at 20 samples a second, come from the telemetry
tap and the monitor feed ("Telemetry and the monitor" below).

### Sessions

The command thread brings the machine up through a *link source*, either
a simulated printer or the config's real devices. With no session, it
tries again every 2 s; the daemon's summary is then `no-device`. After a
fault or a lost link it waits for an explicit `session.reconnect`, which
shuts the machine down with motors released and brings up a new one.

If the config does not load at start, the daemon stays up in the state
`config-error` with the API alone. The config's *kind* says why:
`missing` (no file), `empty` (no printer in it) or `errors`. `ks-printer`
loads through `setup::Setup`, which records the kind and the
diagnostics, with the file id of each, after every load; the state
document, the `config` object and `config.reload`'s result report them.

### Config files over the API

Code: `crates/kiseki-printer/src/setup.rs`, `crates/kiseki-kdl/src/edit.rs`,
`crates/kiseki-kdl/src/overrides.rs`.

The `setup.*` methods (`docs/config.md`, "Editing the config over the
API") run on the files thread, as `files.list` does, so a slow disk never
holds the intake. A write reads the summary at that moment and is
refused while printing or paused. Validation runs the real loaders with
`LoadOptions::overrides`: a map from path to draft text that
`kiseki-config` reads in place of the printer config and its includes,
and `Board::load_with_overrides` in place of a board file and its
bases. A draft counts as an existing file in the include and board
searches. Structured edits splice the text at the byte ranges of the
parsed document; nothing is printed back from a tree, because the `kdl`
crate's printer does not reproduce every shipped file byte for byte.

### Reloading the config

`config.reload`, or SIGHUP, runs on the command thread. It is refused
while a job prints or is paused. One asked for while a bring-up runs
(`connecting`, often an earlier reload's) queues behind it and reads the
file once that bring-up ends, so a second SIGHUP is not refused; like
any queued command, an emergency stop or a shutdown cancels it. While a
SIGHUP's reload still waits in the queue, further SIGHUPs add nothing
(it reads the file as it is when it runs), so a burst of signals queues
one reload.

* A file whose settings are unchanged leaves the session alone. Positions
  do not count (`same_config`), except a macro's line numbers, which the
  running machine reports.
* A file that does not load changes nothing; the errors are answered.
* A changed file ends the session through the reconnect path and starts
  a new one with the new config.

SIGHUP also makes the server read the token file again.

### Eddy calibration sessions

Code: `crates/kiseki-printer/src/eddy.rs`.

`eddy.start`, `eddy.status`, `eddy.accept` and `eddy.abort` run a
calibration session ([chapter 8](08-triggered-stops.md)). The machine
layer owns the session; the daemon adds the session id that
`eddy.accept` names. During a session the machine refuses X/Y motion, and
Z is brought to the bed with `machine.force_move`. An emergency stop
closes the session.

`eddy.sensitivity` measures the tap's sensitivity, with `progress` events
(`eddy-sensitivity`); `eddy.sensitivity_apply` and `eddy.offset_apply` save
that value and the live Z offset ([eddy-probe.md](../eddy-probe.md)). All
three are refused during a job. `calibration.eddy.tap` has the settings in
force, the tap of the last Z homing and the last measured sensitivity.

### Access control

Code: `crates/kiseki-printer/src/auth.rs` (`Tokens`), `server.rs`.

The Unix socket is protected by its file mode and never asks for a
credential. The TCP port binds every address, `0.0.0.0:8780`, unless
`--listen` says otherwise; with `--disable-web-auth` the default is
loopback instead.

On a port bound to an address that is not loopback, or with
`--require-token`, every request under `/api/` and `/monitor/` needs a
credential: `Authorization: Bearer TOKEN`, or the cookie a browser gets
from `POST /api/login`. The web app's files and the paths `/api/auth`,
`/api/login` and `/api/logout` are open, and so are a slicer's
`/api/version` and `/api/files/local` ("Slicers" below). Anything else is answered `401`
after the request head, before any WebSocket upgrade or upload body. The
check runs once per connection, so the messages of an open WebSocket,
an `estop` among them, are not checked again. `--disable-web-auth` turns
both the credential and the `Origin` rule off.

A credential is an *API token*, 32 random bytes in hex, from the token
file `tokens` in the printer's state directory, which
`ks-printer token add|list|remove` edits under a lock, or the *password* of the printer config's `machine`
node. Clients never send the password as typed: they send
`kiseki_api::password_credential`, a SHA-256 with a token's shape, which
the daemon checks as one more token named `(password)`. While the config
has not loaded, the default password is in force. The file format, the
password's rules and the throttle's numbers are given once, in the user
guide.

`Tokens::check` compares in constant time against every token and the
password's credential. The `api-tokens` thread reads the file again when
it changes (it looks once a second) or at SIGHUP, and closes every
connection opened with a token that is gone. A changed password closes
the connections opened with the old one. Wrong credentials are slowed by
a daemon-wide throttle; a right one never is. With the password off and
no token, the daemon refuses to start on an address that needs a
credential.

The `Origin` rule (`server::any_origin`, `origin_allowed`) depends on
the port. A port that needs a credential allows every `Origin`, unless
`--allow-origin` is given; then only those origins and the addresses the
connection reached (`own_origins`) may connect. A port that needs none,
loopback without `--require-token`, always refuses an `Origin` other
than the address the connection reached or one named with
`--allow-origin`: without that rule any web page open in a browser on
the same machine could drive the printer through the loopback port.
`--disable-web-auth` allows every origin.

The open rule leaves two risks on a port with a credential. A page that
reaches the daemon by DNS rebinding is same-origin with itself, and can
log in with a password it knows. A page of another service on the same
host is same-site, and can ride the browser's cookie. Both are accepted
in [`docs/decisions.md`](../decisions.md).

How a user sets this up is in "Access" in
[Running Kiseki](../user/06-running-kiseki.md#access), and the details above
are in [Access in detail](../user/06a-access-in-detail.md).

### Files, uploads and the job journal

Code: `crates/kiseki-printer/src/files.rs`, `journal.rs`, `firmware.rs`.

Print files live in one flat directory, `files/` in the data directory,
shared by every printer. A name is a single path component, and nothing
outside the directory is ever opened.

**Uploads** (`PUT /api/files/NAME` on the TCP port) run on the server's
connection threads, never on a core thread, under the same `Origin` rule
as the WebSocket. A file is written under a temporary name, synced and
renamed into place. Uploads and deletes are refused for the file of the
running job. `GET /api/files/NAME` (and `HEAD`) answers a listed G-code
file as an attachment, streamed from the opened handle; the daemon checks
that it is a regular file, not a symbolic link, and the same inode it
listed.

A refused upload (here, on the firmware paths, or for a missing or wrong
token) is answered before its body is read. The server then shuts its
sending side and drops what the client still sends, for at most 2 s and
64 MiB in all (`kiseki_httpd::end_refused`): closing with unread data
resets the connection, and the client can lose the answer. A client that
is still sending at that limit can lose it all the same. A request that
declares no body is closed at once.

**Slicers** (`server/octoprint.rs`) use the smallest part of OctoPrint's
protocol that tests a connection, uploads and prints:

| request | answer |
|---|---|
| `GET /api/version` | `{"api", "server", "text"}`; a slicer accepts the printer when `text` begins with `OctoPrint` |
| `POST /api/files/local`, `multipart/form-data`: `file`, `print` (`true` starts it), `path` (only empty) | `201` with `files.local.name` once the file is stored and, with `print`, its job has started; else an error status with an `ApiError` |

The file goes through the same temporary file and rename as a `PUT`, and
the start is an ordinary `job.start`. One that still waits behind another
command after 5 s is withdrawn (`DaemonHandle::withdraw_start`), so that no
print begins after the slicer was told of a failure. A file whose job did
not start stays, and the message says so. At most four of these uploads are
served at once, so that clients without a token cannot take every
connection place. Both requests are handled
before the token check, and `X-Api-Key` is ignored. Because a browser sends
such a `POST` to another site without asking first, the upload always
applies the `Origin` rule of a port without a token, whatever the port
allows elsewhere.

**Firmware.** A daemon that runs from a release package also serves
`GET /api/firmware/request` and `PUT /api/firmware/images`, for images
built on another machine. It runs the package's own `ks-fw` as a child
process for both, and links no zip reader of its own. In a checkout and
in a deploy tree these paths answer `404`.

**The job journal.** The command thread records the job at its start, on
every state and layer change and at its end. It hands the record to the
journal writer and never waits for the disk. The writer stores it as
`job.json` in the printer's state directory, written whole through a
temporary file. If the daemon starts and finds an unfinished journal, it
shows that job as `interrupted`. It never resumes it.

### Telemetry and the monitor

Code: `crates/kiseki-machine/src/telemetry.rs` (the tap),
`crates/kiseki-telemetry` (the record types),
`crates/kiseki-monitor` (history, feed, recordings),
`crates/kiseki-printer/src/monitor.rs` (the feed in the daemon).

The *tap* is a sampler thread inside the machine. It hands
newline-delimited JSON records to an in-process sink: a `hello` record,
then a `snap` 20 times a second, and derived `event`s. With
`--no-telemetry`, or in a one-shot run without `--telemetry`, nothing is
constructed; with no sink attached, nothing is sampled. The tap is a
diagnostic stream, not the host's public API.

The sink's reader is the *feed*, the `monitor-feed` thread. It keeps the
history within a byte budget (`--telemetry-history-mb`, 32 MB by
default), and the TCP port serves it at `/monitor/ws` and
`/monitor/history`. The feed handles untrusted clients, so a panic in it
must not end a print. All feed code runs inside `monitor::contain`: a
panic there turns the feed off for good, its paths answer `503`, and the
machine is untouched.

`ks-printer replay` serves a recording with the same feed code and the
built web app, with no machine. The format and the record fields are in
[`docs/monitor.md`](../monitor.md).

### One-shot commands

`ks-printer check`, `run FILE`, `exec LINE...` and `exec --file FILE`
bring up the same core. By default they have no listener and use a
private temporary data directory. `run` and `exec` send one command
through an in-process client (`LocalClient`, `oneshot.rs`) and end
through the daemon's shutdown. Under `--sim` they run virtual time as
fast as the CPU allows, unless `--sim-pace` or `--sim-realtime` says
otherwise. `check` opens nothing: it loads the config and prints its
summary or its errors.

### Signals and failures

The `signals` thread turns signals into requests:

| signal | in the daemon |
|---|---|
| SIGHUP | `config.reload`, and the token file read again |
| SIGUSR1 | an emergency stop |
| SIGINT, SIGTERM | shut down; a second one exits at once |

When any thread of the process fails, the `fatal-watch` thread halts the
machine and the process exits with code 70. The feed is the one
exception, as described above.

### Shutdown order

`Daemon::shutdown` works in an order that keeps the machine safe even if
the disk hangs:

1. Close the queue. Cancel the job or abort the console command; if that
   takes longer than 1 s, halt the machine.
2. Stop the intake, the actions thread and the publisher, waiting at most
   2 s for each. If one does not end, halt the machine.
3. The command thread closes the session (`Machine::shutdown`): heaters
   off, devices halted, motors released.
4. Only then stop the journal writer, after at most 5 s for its last
   record, and the files thread. Neither touches the machine.

## Front ends

Every front end is a client of the API and holds no machine state of its
own.

**`ks`** (`crates/kiseki-cli`). Each command opens a connection on the
Unix socket, sends one request (`client.rs`) and renders the answer with
`kiseki_api::text`. `upload` and `monitor` use the TCP port. The library
target `kiseki_cli` holds the client, the console runner
(`console.rs`), the line editor (`editor.rs`) and the terminal pieces
(`term.rs`), which `ks-tui` shares.

`ks console` keeps one connection open. While a line waits for its
answer, a typed immediate word (`estop`, `abort`, `pause`, `cancel` and a
few others, and the G-code `M112`) is sent at once on the same connection, and the intake
answers it without the queue. Ctrl-C sends `machine.abort`. The console
runner drives a front end through the `Front` trait: plain lines for a
pipe, the line editor for a terminal, or `ks-tui`'s screen.

**`ks-tui`** (`crates/kiseki-tui`) is the full-screen terminal front end;
`ks tui` starts it. Its main thread runs the console runner with the
TUI's `App` as the front end and reconnects every second when the daemon
is gone (`session.rs`). Its input thread reads the terminal. Ctrl-\
pressed twice sends an `estop` from the input thread on a connection of
its own (`stop.rs`), so nothing the main thread does can delay it: not an
upload, not a daemon that does not answer. For the same reason `ks-tui`
decodes the terminal's bytes itself (`tty.rs`), since the usual reader can
swallow the stop key in an unfinished escape sequence. A panel's key table
(`Panel::keys`, `panel.rs`) is both what the footer shows and the only way
a key reaches the panel, so no key acts that is not shown.
`ks-tui` never writes its settings file, and an error in it never keeps
the program, and with it the stop, from starting.

**`ks-gui`** (`crates/kiseki-gui`) is the touchscreen front end, on the
Linux framebuffer. Its session uses the client of `kiseki_cli` and its
stop the `StopLine` of `kiseki-tui`, each on a connection of its own. Its
touch thread sees every touch first and sends the stop itself, so nothing
the session does can delay it. See
[`crates/kiseki-gui/README.md`](../../crates/kiseki-gui/README.md).

**The web app** (`web/`, Svelte and TypeScript) is served by the daemon
on its TCP port. It talks to `/api/ws`, keeps a copy of the object model
and reads the monitor feed. Its TypeScript types are checked against the
Rust types through a fixture (`crates/kiseki-api/tests/fixture.rs`
writes `web/src/lib/api/fixture.json`). See
[`web/README.md`](../../web/README.md).

**`ks-moonraker`** (`crates/kiseki-moonraker`) puts a Moonraker-compatible
API in front of the daemon, for the Fluidd and Mainsail web front ends.
It is a separate process with one connection to the daemon's Unix socket
(`link.rs`), uploads through the daemon's TCP port, and its own listener
(by default `127.0.0.1:7125`) with Moonraker's HTTP routes and a JSON-RPC
WebSocket. It builds Klipper-shaped printer objects from the daemon's
object model (`view.rs`). A client thread never waits for the daemon; a
method that needs a daemon call is answered later from the reader
thread. The daemon knows nothing of it.

**`ks monitor`** (`monitor_cmd.rs`) is the plain summary and recorder
of the monitor feed, a WebSocket client of `/monitor/ws`; on a terminal
it starts `ks-tui --tab monitor`, whose Monitor tab (`kiseki-tui`
`feed.rs`, `monitor.rs`) is the full-screen view (`docs/monitor.md`).

## Virtual time

Code: `crates/kiseki-time/src/lib.rs`.

Host code never calls the OS clock, never sleeps and never blocks on a
standard-library primitive directly. Every timestamp, sleep, timeout and
blocking wait goes through a `kiseki_time::Clock`, which is either real
or a handle to a virtual `World`.

A `World` is a deterministic discrete-event scheduler. Host threads stay
OS threads but share a run token: only one runs at a time, and it gives
the token up only when it blocks through the clock (`Clock::sleep`,
`Monitor::wait_until`, `Joiner::join`). Simulated devices and link
deliveries are scheduled callbacks, not threads. When every thread is
blocked, virtual time jumps to the next event.

This gives three things:

* **Determinism.** The same inputs give the same interleaving and the
  same timestamps on every run, whatever the OS scheduler does.
  End-to-end tests with several devices, drifting clocks and link jitter
  repeat to the bit.
* **Exact bounds.** A test can assert a latency bound derived from the
  injected delays, with no margin for scheduling noise.
* **Speed.** A simulated print runs tens to hundreds of times faster than
  real time.

Threads are spawned through the clock. `Clock::spawn_daemon` starts a
*daemon participant* for periodic housekeeping, such as the machine's
service thread or the hub's pollers; it does not count when the world
decides whether everyone is blocked.

The rule is enforced by `clippy.toml` (`disallowed-methods`:
`Instant::now`, `thread::sleep`, `thread::spawn`, condition-variable
waits, channel receives and more), as part of
`cargo clippy --workspace --all-targets`. Code that is real-time by
nature (real transports, the daemon's sockets, `kiseki-time` itself) opts
out explicitly.

A virtual world fails fast instead of hanging. A deadlock, a panicking
callback or a thread holding the run token too long in real time each
make every participant panic, with a message naming the threads involved
and what each waits for.

`ks-printer serve --sim` runs a virtual world paced to real time by
default; a one-shot runs it as fast as it can.

In virtual time the host is infinitely fast, so "the host was too slow
to feed a stream" cannot happen in a virtual test. Only the few real-time
tests cover it ([chapter 10](10-simulator-and-tests.md)).

## Tests

The daemon's tests drive the core in virtual time through `LocalClient`,
without sockets, except where a file says otherwise. They are in
`crates/kiseki-printer/tests/`:

| file | covers |
|---|---|
| `integration/daemon.rs`, `control.rs`, `fatal.rs` | the command queue, the stop latch, abort, clear, reload, the event log, failed threads |
| `integration/actions.rs`, `control_page.rs` | output actions, factors, offsets, jog, the all-off |
| `integration/objects.rs`, `diagnostics.rs`, `macro_objects.rs` | the object model and its deltas |
| `integration/files.rs`, `upload.rs`, `firmware.rs` | files and the journal; uploads and firmware on real sockets |
| `integration/token.rs` | tokens and the password |
| `integration/batch.rs`, `eddy.rs`, `gaps.rs`, `resonance.rs` | `gcode.batch`, eddy sessions, the calibration and probing methods |
| `integration/monitor_feed.rs`, `replay.rs` | the monitor feed and its containment, replay |
| `integration/oneshot.rs`, `oneshot_bin.rs` | the one-shot commands |
| `devices.rs`, `ownership.rs` | a device that is absent, lost or returns; device locks |
| `server.rs`, `signal.rs` | the sockets and signals of the binary |
| `real_device.rs` | the binary in real time against a simulated printer on a pty |

The client's tests are in `crates/kiseki-cli/src/tests_client.rs` and
`crates/kiseki-cli/tests/client_bin.rs`; `ks-tui`'s are in
`crates/kiseki-tui/src/tests_*.rs`; `ks-moonraker`'s in
`crates/kiseki-moonraker/tests/`.

## Invariants

| invariant | why |
|---|---|
| the device's build hash equals the one computed from the board file and link the config names | pin and input numbering on both sides come from that file and link |
| a move is refused before anything is sent, or the machine faults | no half-sent motion in an unknown state |
| the planned window always ends at rest | no underrun from missing input |
| host code takes time only from `kiseki-time` | every simulated test is deterministic |
| the machine's state is locked with `kiseki_time::Lock`, never a std mutex held across a wait | a blocked std mutex would stall a virtual world |
| any machine fault sends duty 0 to every heater first | heaters must not outlive a faulted machine |
| a device is opened only by the process holding its lock | two hosts on one board would kill a print |
| reads never restart a device's host-loss timer | only a live host may keep motors energised |
| the emergency stop never waits behind the command queue | a stop must act at once whatever is running |
| server threads never touch the machine | a slow or hostile client cannot hold the machine |

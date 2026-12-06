# 9. Host

The host side is a set of library crates with one front end for a whole
printer, the host daemon `kiseki-printer` (slices 1 to 3b and eddy
calibration, see "The daemon" below). It runs as a long-lived daemon or
as a one-shot command (`check`, `run`/`print`, `exec`, `exec --file`)
through the same core. `kiseki-cli` is the daemon's client, and
`kiseki-device` the device-level debug tool, which talks to one device
without a printer config. The standalone `kiseki-cli --config` path that
drove a whole printer in-process was removed in slice 6 of
[`docs/binaries-proposal.md`](../binaries-proposal.md) (section 24). The daemon, its client and
the one-shot commands have run against the SKR and the Eddy USB on the
Ender 3, up to print jobs (chapter 12 lists what has not). Tokens, extensions and the object model are
design only ([`docs/extensions-and-api.md`](../extensions-and-api.md),
[`docs/daemon-proposal.md`](../daemon-proposal.md) slices 4 and 5).

Reference: [`docs/host-architecture.md`](../host-architecture.md).

## Layers

```mermaid
flowchart TB
    CLI["kiseki-printer (daemon, one-shot),<br/>kiseki-device"]:::host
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

Every G-code command maps to one or a few `Machine` calls, so G-code is one
front end of the core API and not a special path. Modal state stays in the
`Interpreter`: G90/G91, M82/M83, the G-code E, G92 offsets, the speed and
flow factors, and the firmware retraction state of `G10`/`G11` (retracted
or not, the z-hop, which is outside the logical Z;
[`docs/config.md`](../config.md) "Firmware retraction"); the machine sees
only ordinary moves. Since that state describes what was queued, the
interpreter forgets it whenever `Machine::motion_drops` moves (every fault and
every clean queue stop, an aborted dwell included, even with nothing
queued), checked before and after
every command, and by the arc calls the job runner makes directly
(`arc_begin`, and around every chord in `arc_step`). The hop is added in
one place, `Interpreter::linear`, which builds both `G1` and every arc
chord; an arc starts from the logical position without it
(`Interpreter::logical`).

**Arcs.** `G2`/`G3` never reach the machine as arcs: the G-code layer
(`crates/kiseki-gcode/src/arc.rs`) cuts each into chords of equal angle,
as few as keep every chord within `CHORD_TOLERANCE` (0.01 mm) of the true
arc (chord height `r (1 - cos(a/2))`), at most `MAX_CHORDS` (1024), the
last ending exactly on the commanded point. The step uses the half-angle
form `4 asin(sqrt(tol / 2r))` and the points are computed as offsets from
the start, never from the centre's coordinates, so any finite radius
(tested up to 1e18 mm) gives finite chords that advance monotonically; an
arc whose whole sagitta is within the tolerance is one chord. An `I`/`J`
end within `FULL_CIRCLE_SNAP` (0.0001 mm) of the start is a full circle.

`Interpreter::arc_begin` checks everything it can first (X/Y homed, the
geometry, every chord end inside the axis limits with the live offset
taken once for the whole arc), so a malformed arc queues nothing and
changes no modal state, F included; it returns an `ArcRun` with the chord
targets and E shares. `Interpreter::arc_step` queues one chord through the
same `Interpreter::linear` as a `G1` (absolute logical target, relative E
share, the arc's offset snapshot), so G92, M220/M221, the limits and the
cold-extrusion guard apply unchanged. E is shared by chord length, Z goes
linearly along the sweep (a helix), and the G-code E is set to the
commanded value after the last chord, so M82 totals are exact.
`Interpreter::execute` steps the whole arc at once (console, `exec`,
macros outside a job); the job runner steps it itself and serves cancel,
pause and console lines between chords (`Runner::exec`), so a long arc
holds up job control no longer than a `G1` line does. The machine's
per-move checks (the queue-time extrusion guard, a fault) can still refuse
a later chord: the chords before it stay queued and the interpreter's E
and applied offset are those of the queued chords (`linear` updates them
per chord); F keeps the line's value unless the first chord was refused. A
cancel mid-arc leaves the same state. Only the XY plane (`G17`, accepted
as a no-op) is built; `G18`/`G19` are parse errors (bean ksk-mnd3).

## Configuration

A printer config (KDL, `kiseki-config`) names devices, each with a board file
and a link, and describes steppers, kinematics, axes with endstops and
homing, the extruder, heaters, fans, the probe, Z tilt and bed mesh. Resources
are named as `device:resource` (`main:X-STOP`, `tool:Probe.1`); the loader
resolves each against the board file and reports errors with file, line,
column and a did-you-mean suggestion (`kiseki-kdl`).

A board file (`kiseki-board`) describes one board: MCU, flash, bootloader,
links, steppers and their drivers, heaters, fans, thermistors, inputs,
headers and jumpers. It is used twice: by the firmware build, which generates
the pin tables from it, and by the host, which resolves config names against
it. A hash ties the two together: the device reports the *device build hash*
it was built with (`kiseki_board::Device::build_hash`: the board file's hash
plus the chosen link's name, with the image's firmware options folded in:
`BuildOptions::build_hash`) and the host refuses a mismatch.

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

A bring-up that fails after the first device answered makes every started
device safe before it returns the error (halt, heaters off, motors
released; ksk-qung). Identify and describe are reads and never restart a
board's host-loss timer, so a refused board still releases what a dead
host left energised.

**One owner per device.** Every host open of a device goes through
`kiseki_link::owner` first: an exclusive non-blocking `flock` on a lock file
per device node, USB identity, CAN interface and CAN id, in
`$KISEKI_LOCK_DIR` (else `/run/lock/kiseki` for root, else `$XDG_RUNTIME_DIR/kiseki`; an unset one refuses). `SerialLink::open` and
`SocketCanIo::open` take it themselves; `open_links_with` claims every
device of the config, all or nothing, before opening any. A second daemon or
`kiseki-device` is refused before it sends a byte. The kernel drops the lock
with the owner's last descriptor, so there is no stale lock to clean up
(ksk-67fo, `docs/daemon-proposal.md` section 13; simulator and ptys only,
hardware test 227).

**Liveness.** Each device halts and releases its drivers when the host-loss
timer runs out (chapter 3). The machine makes every device's client a
*session*: its background clock exchanges are `kiseki/host/alive`, the
lifeline, and long waits send one every 250 ms (`LIFELINE_MAX_PERIOD`, a
quarter of the 1 s minimum timeout). Only commands and the lifeline restart
the timer; reads (status, describe, identify, a plain `kiseki/clock`) never
do, so a monitoring tool cannot keep a dead host's motors energised
(ksk-ah7s, `docs/protocol.md` "Host liveness"; hardware test 228).

Input pulls, heaters, fans and the probe are also configured on the devices
during bring-up. Moves and homing need `Ready`. A move refuses unhomed axes and targets
outside the axis limits. The exception is a force-move
(`Machine::force_move`, G-code `FORCE_MOVE X= Y= Z=`, daemon
`machine.force_move`): a relative X/Y/Z move, homed or not, with no limit
check, that unhomes every axis it moves; it is how Z is brought to the bed
for eddy calibration. Toolhead velocity and acceleration can be lowered at
run time for later moves (`Machine::set_toolhead_limits`, G-code
`SET_VELOCITY_LIMIT`), capped at the config's values; homing, probing and
other moves the machine makes itself keep the config's values
([`docs/host-architecture.md`](../host-architecture.md) "Toolhead limits
at run time").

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
path speed. `MotionStats` records the least queued motion per device; `kiseki-printer exec --file --stats` and
`kiseki-cli batch --stats` print it after a run.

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
`ClockModel` fits `tick = offset + rate * t` by least squares over the
fastest samples (8 to 24 lowest round trips) of the last 128; a reply that
waited for a USB poll frame has a late midpoint, so slow samples are left
out. `uncertainty(at)` is a high-confidence bound on the error at a given
instant from the kept samples' extra round trips, an estimate of the best
sample's own wait (residual spread or round-trip spacing, whichever is
larger) and a 3 ppm rate wander; it grows with distance from the sampled
interval, which is why triggered moves take extra samples afterwards.
Below 10 samples each counts with half its round trip. A break test and a
per-sample check restart the fit from the recent samples when the window
stops following one line (a rate step, a link turning noisy). It does not
cover a constant asymmetry between a link's two directions; the full list
of what it rests on is in host-architecture.md "Clock maintenance". Every sample instant is dithered by 0 to 1 ms
(`clock::sample_dither`) so a fixed sampling period cannot lock onto one
phase of the poll frame (host-architecture.md "Clock maintenance",
ksk-23tv).

Device ticks are 32 bits on the wire and wrap (every 537 s at 8 MHz);
`TickExtender` widens them to 64 bits. After a gap of more than a quarter
of 2^31 ticks between samples (67 s at 8 MHz, e.g. a machine Faulted for
minutes, which samples nothing) the model drops its old samples and starts
over from the new one, so a re-sync never mixes with a stale fit. The machine samples every device's
clock in the background (`Machine` service loop) and the queue takes its
samples asynchronously so a slow link never delays feeding another device.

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
(record types), [`crates/kiseki-monitor`](../../crates/kiseki-monitor/src/main.rs).

The **tap** is a sampler thread inside the host that writes newline-delimited
JSON to a local socket: a `hello` record, then a `snap` 20 times a second and
derived `event`s. Without `--telemetry` nothing is constructed, and with no
client connected nothing is sampled. It is a diagnostic stream, not the
host's public API.

`kiseki-monitor` is a separate program that reads the stream. It shares only
the record types with the host. It has a terminal UI, can record and replay
streams, and serves a WebSocket feed plus the built `web/` front end.

Reference: [`docs/monitor.md`](../monitor.md).

## The daemon (slices 1 to 3b, binaries, eddy calibration)

Code: [`crates/kiseki-printer`](../../crates/kiseki-printer/src/core.rs),
[`crates/kiseki-api`](../../crates/kiseki-api/src/lib.rs),
[`crates/kiseki-httpd`](../../crates/kiseki-httpd/src/lib.rs).

`kiseki-printer` wraps the layers above in a long-running process: it owns
one `Machine` (on a simulated printer with `--sim`, else on the config's
devices), the console's
`Interpreter` and the running `Job`, and serves a JSON API to several
clients. It adds no motion, thermal or protocol behaviour.

```mermaid
flowchart LR
    cli["kiseki-cli<br>(client, console)"] -- "Unix socket, JSON lines" --> srv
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

* **Core and server.** The core (`core.rs`) takes time and blocks only
  through `kiseki-time`: a command thread, an intake thread, a files
  thread (`files.list`, `files.delete`: directory I/O never sits in
  front of an emergency stop), a journal writer (`daemon-journal`) and a
  publisher. No file I/O happens under the state lock (`Live`): the
  latch file is written by an estop after its halt and removed by a
  recover with the lock released (the race is decided by `estop_seq`,
  `docs/daemon-proposal.md` section 15). The server (`server.rs`) is the one module on real sockets;
  its threads never touch the machine and never wake a virtual world: they
  push into an inbox the intake polls every 10 ms (on a real clock the
  push wakes it at once).
* **Daemon or one-shot (binaries slices 1 and 2).** `main.rs` is the
  daemon by default. `check`, `run FILE` (alias `print`), `exec LINE...`
  and `exec --file FILE [--stats]` bring the same core up with no
  listener unless `--socket`/`--listen` is given, in a private temporary
  data directory unless `--data` is, wait for the session, run one
  command over an in-process `LocalClient` (`oneshot.rs`: `run_job`,
  `exec_lines`, `exec --file` through `gcode.batch`, lookahead across
  lines, no job) and end through the daemon's shutdown. Exit codes are
  constants in `oneshot.rs` (0 done, 1 failed, 2 cancelled, 3 not ready,
  64 usage, 70 a daemon thread failed, 130/131 signals); the first
  SIGINT/SIGTERM cancels or aborts, the second sends an emergency stop.
  Under `--sim` the one-shot modes run virtual time as fast as possible.
* **API beyond G-code (binaries slice 3).** `convert.rs` turns machine
  data into API values for what the old standalone `machine` prompt did:
  `machine.endstops`, `heater.calibrate` (progress events; `machine.abort`
  ends it with the heater off), `probe.at`, `mesh.get`, `sensors[]` and
  `leds[]` in the state document, and `progress` events from Z tilt and
  bed mesh.
* **Eddy calibration (`eddy.rs`).** `eddy.start`, `eddy.status`,
  `eddy.accept` and `eddy.abort` run a calibration session (no G-code);
  its state is the `eddy` object of the state document. During a session
  X/Y motion is refused in the machine layer; Z is brought to the bed with
  `machine.force_move`; disable, reload and reconnect end a session. The
  clients are `kiseki-cli eddy ...` and the web `#/calibration` page
  ([`docs/eddy-calibration-daemon-proposal.md`](../eddy-calibration-daemon-proposal.md)).
* **The client (`kiseki-cli`, binaries slice 5).** `client.rs` puts one
  command on a `Conn` over a `Transport` (the Unix socket; in the tests an
  in-process `LocalClient` in virtual time) and renders with
  `kiseki_api::text`. `console.rs` keeps one connection: while a line
  waits for its answer, a `Watcher` looks at the inputs every 50 ms and
  sends the immediate words (`estop`, `abort` for Ctrl-C, `skip-dwell`,
  ...) on the same connection; the intake answers them without the queue.
  The console's runner talks to its front end through the `Front` trait:
  plain lines for a pipe, the line editor on a terminal (`editor.rs`: the
  editing state machine, history, completion; `term.rs`: raw mode, output
  above the prompt) and the full-screen `kiseki-cli tui` (`tui.rs`, on
  ratatui: a status panel from the `state` topic, a scrollback log, the
  input line).
* **Live G-code offset.** `SET_GCODE_OFFSET` and the immediate
  `gcode_offset.set`/`adjust` requests keep one user offset per daemon
  session, separate from G92. The G-code layer adds it to every move
  target from the next X/Y/Z move on, before bed-mesh compensation, with
  a per-command change limit
  ([`docs/gcode-offset-proposal.md`](../gcode-offset-proposal.md)).
* **One queue.** Everything that changes the machine runs on the command
  thread, one command at a time, so every client shares one modal G-code
  state. A print occupies it; meanwhile other queued commands are refused.
* **Immediate commands.** The emergency stop and job pause, resume and
  cancel are handled by the intake and never wait for the queue. The stop
  is `Machine::halt`: heaters off, every device halted, Faulted, motors
  kept enabled.
* **The stop is a latch.** It always halts (never decided from published
  state), cancels every queued command, and stays set until a
  `machine.recover` requested after it has succeeded. Until then the
  intake queues nothing else and the machine's recover gate
  (`Machine::set_recover_gate`, asked under the machine lock) refuses
  every recover, so a recover already on its way, or an `M999` in a job
  file, cannot undo a stop.
* **State.** One typed state document, rebuilt at least every 250 ms and
  after every command, pushed to subscribers of the `state` topic; events,
  the shared console and job progress are further topics. The publisher
  never waits for the machine lock (`Machine::try_status`): during a
  homing approach the document still advances and shows the running
  command, with the machine part marked by its age (`machine_age_s`).
* **Sessions (slice 2).** The command thread brings the machine up
  through a *link source* (`sim_source` or `real_source`, which calls
  `open_links_with`). With no session it tries again every 2 s; after a
  fault or a lost link it waits for an explicit `session.reconnect`,
  which shuts the machine down (motors released) and brings up a new
  one. The stop latch spans sessions: a machine that appears while it is
  set is halted at once. The telemetry tap's sockets outlive a session
  (`Tap::detach`).
* **Reload, abort, clear, log (slice 2b).** `config.reload` (and
  SIGHUP) runs on the command thread: an unchanged file does nothing, a
  broken one changes nothing, a changed one ends the session through the
  reconnect path and brings it up with the new config (the latch is
  untouched). `machine.abort` calls `Machine::abort` for the running
  console command (no latch, the queue is kept; refused during a job; the result's `effect` says whether it was passed on: a reload, reconnect or recover is `not-abortable`);
  `queue.clear` drops what waits; `log.get` pages the kept event log
  (`docs/daemon-proposal.md` section 14).
* **Files and the job journal (slice 3a).** Uploads (`PUT
  /api/files/NAME` on the TCP port, `files::store`: a temporary name,
  `fsync`, rename) run on the server's connection threads; they and
  `files.delete` are refused for the running job's file
  (`DaemonHandle::file_in_use`). The command thread records the job at
  its start, on state and layer changes and at its end into a one-record
  slot (newest wins) and never waits for the disk; the `daemon-journal`
  thread writes it to `job.json` (`journal.rs`: temporary, `fsync`,
  rename). At start an unfinished journal becomes the `interrupted`
  `last_job`, never resumed. `Server::shutdown` joins every server thread
  (`docs/daemon-proposal.md` section 15).
* **Shutdown order** (`Daemon::stop`). Cancel the job or abort the
  console command, polling, with a halt after 1 s and giving up after
  5 s; stop the intake and publisher and wait at most 2 s each (one left
  running gets the machine halted, heaters off, and an `error` event);
  then the command thread closes the session (`Machine::shutdown`:
  heaters off, devices halted, motors released); only then the journal
  writer (at most 5 s for the last record) and the files thread (at most
  2 s), which never touch the machine. A hung disk therefore never keeps
  a heater on. The command thread's own join is not bounded.
* **Console lines during a job (slice 3b).** A `gcode.run` while
  printing or paused bypasses the command queue (the command thread is
  inside `Job::run`): the intake hands it to the job's console inbox,
  `JobHandle::inject`, with an answer callback; the runner runs waiting
  lines at each look at its flags (`Runner::serve_console`: before every
  file line, while pausing, paused and in a heat wait) under an allow-list
  (heater and fan changes at once through `set_temperature`/`set_fan`,
  reports, `M220`/`M221`, `SET_LED`; anything that moves, changes modal
  state or waits is refused). `job.cancel`, the job's end, `estop` and
  `queue.clear` answer waiting lines `cancelled` (`drop_injected`)
  (`docs/daemon-proposal.md` section 16,
  [`tests/job_console.rs`](../../crates/kiseki-gcode/tests/job_console.rs)).
* **Tests** drive the core in virtual time through an in-process client
  (`LocalClient`), without sockets
  ([`tests/daemon.rs`](../../crates/kiseki-printer/tests/daemon.rs);
  device absence, loss and return in
  [`tests/devices.rs`](../../crates/kiseki-printer/tests/devices.rs);
  reload, abort, clear and log in
  [`tests/control.rs`](../../crates/kiseki-printer/tests/control.rs);
  files and the journal in
  [`tests/files.rs`](../../crates/kiseki-printer/tests/files.rs), uploads
  and the server's shutdown on real sockets in
  [`tests/upload.rs`](../../crates/kiseki-printer/tests/upload.rs);
  `gcode.batch` in [`tests/batch.rs`](../../crates/kiseki-printer/tests/batch.rs),
  slice 3's methods in [`tests/gaps.rs`](../../crates/kiseki-printer/tests/gaps.rs),
  eddy sessions in [`tests/eddy.rs`](../../crates/kiseki-printer/tests/eddy.rs),
  the one-shot loops in [`tests/oneshot.rs`](../../crates/kiseki-printer/tests/oneshot.rs)
  and the binary's one-shot modes in
  [`tests/oneshot_bin.rs`](../../crates/kiseki-printer/tests/oneshot_bin.rs)); one
  real-time test runs the binary without `--sim` against the simulated
  printer on a pty
  ([`tests/real_device.rs`](../../crates/kiseki-printer/tests/real_device.rs)).
  The client is tested in `crates/kiseki-cli/src/tests_client.rs` and
  `crates/kiseki-cli/tests/client_bin.rs` (the binary against a daemon,
  the refusal of the removed `--config`).

The web types are checked against the Rust types through a fixture, as the
telemetry types are (`crates/kiseki-api/tests/fixture.rs`,
`web/src/lib/api/schema-check.ts` for field names and types,
`web/src/lib/api/schema.test.ts` for enum values).

Reference: [`docs/daemon-proposal.md`](../daemon-proposal.md), sections 12
to 16 for what is built; [`docs/binaries-proposal.md`](../binaries-proposal.md)
sections 15 to 19 for the binaries; [user guide page 9](../user/06-running-kiseki.md).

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

Why this exists:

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
real-time tests cover it (chapter 10; bean ksk-7q0o).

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

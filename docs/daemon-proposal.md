# Host daemon proposal

Status: **ACCEPTED, nothing built** (2026-11-30, bean ksk-a7ay epic; slice 1
ksk-7chf). The user confirmed the eight decisions of section 10 as
recommended on 2026-11-30 (DECIDED rows 1 to 8 under "Host daemon" in
[decisions.md](decisions.md)); everything else here is PROPOSED or OPEN as
its row there says. The daemon wraps code that exists
(`kiseki-machine`, `kiseki-gcode::job`, the telemetry tap) and adds no
motion, thermal or protocol behaviour.

Sources: [host-architecture.md](host-architecture.md) (implemented layers,
daemon DESIGN text), [extensions-and-api.md](extensions-and-api.md),
[config.md](config.md), [monitor.md](monitor.md), and the code named per
section. Section 11 lists where this proposal disagrees with the older
DESIGN text.

## 1. What it is, process model

**Is:** one long-running process per printer, `kiseki-daemon`, that owns the
machine for as long as the printer is on, accepts commands from several
clients at once (CLI, web UI, later extensions), runs one print job at a
time, and publishes state. It is the only process that opens the device
links.

**Is not:** a planner or a safety device (both exist below it: the machine
layer, device-side thermal safety, the device host-loss timeout); a
telemetry store (that stays `kiseki-monitor`); a job queue, print history
or webcam server; an extension host (slice 5 only names the seams).

**One process, threads, no async runtime.** `Machine` is a blocking,
thread-safe API, and `kiseki-time` schedules OS threads that block only
through a `Clock`. An async runtime keeps its own timers, parking and
worker threads outside any `World`; the clippy list in `clippy.toml` names
`std` calls only and would not see them, so the virtual-time rule would be
broken silently. `kiseki-monitor` already serves WebSockets without a
runtime (synchronous `tungstenite`); the daemon does the same.

The crate is split in two layers so that the rule holds by construction:

| layer | where | time | threads |
|---|---|---|---|
| **core** | `kiseki-daemon` lib (`Daemon`, `DaemonHandle`) | only `kiseki_time::Clock`; clippy-enforced as every host crate | participants of the clock: command, intake, publisher |
| **server** | `kiseki-daemon` module `server` (sockets, framing, static files) | real time, real sockets; `#[allow(clippy::disallowed_methods)]` on this module only, as the real-time transports have | plain OS threads, one acceptor plus two per connection; never a participant, never touch the machine |

Threads of the core (all spawned through the clock):

| thread | kind | does |
|---|---|---|
| **command** | participant | owns the *session* (the `Arc<Machine>`, the console `Interpreter`, the running `Job`); executes the queued commands one at a time; every blocking machine call (`home`, `move_to`, `Job::run`, bring-up, `recover`) happens here and nowhere else |
| **intake** | participant, wakes with a deadline | takes requests out of the server's inbox; answers reads from the published state; runs immediate commands (section 3); puts queued commands on the command queue (`Monitor`) |
| **publisher** | daemon participant | every 250 ms and on a change: one short look at the machine (`Machine::status`, job status through `JobHandle::status`), builds the state document and the events, hands them to subscribers |
| machine's own | as today | motion thread, service thread, hub reader/writer per link, telemetry tap sampler |

**The bridge between server and core** is the one place where real time
meets the clock. Server threads push a parsed request into the inbox (a
`std` mutex held for the push only) and wait for the answer on their own
real-time queue; they never block through the clock. The intake thread
waits on the inbox `Monitor` with a deadline: on a real clock the push
wakes it at once; in a virtual world a thread outside the world may not be
relied on to wake a participant at a deterministic instant, so the intake
polls every 10 ms of virtual time (the tap's `accept` poll is the same
pattern, at 50 ms). Whether `Monitor::notify_all` from a non-participant is
sound in a virtual world is checked in slice 1; the design does not need it.
Outbound queues per connection are bounded and never block the core:
responses and events are kept, state documents are replaced by the newest,
a client more than 1 MiB behind is disconnected (the tap's rules).

Tests and in-process users skip the server entirely: `DaemonHandle::call`
and `DaemonHandle::subscribe` are the same entry the intake uses, callable
from any participant (section 8).

## 2. States

The daemon state is three fields; a client-facing `summary` is derived
from them and is the only thing most front ends need.

| field | values |
|---|---|
| `config` | `ok` / `error` (diagnostics list) |
| `session` | `none` / `connecting` / `up` / `closing` |
| `machine` (session `up`) | `kiseki_machine::State` unchanged: `connected`, `configured`, `ready`, `faulted(reason)`, `shutdown` |
| `job` | `kiseki_gcode::job::JobState` unchanged, or none |

| `summary` | when | machine side |
|---|---|---|
| `config-error` | config does not load; API is up, nothing else | no machine |
| `no-device` | config ok, no session; bring-up failed or not tried; retried every 2 s (decision 6) | no machine; `last_error` names the device and the reason (`NoAnswer`, `BoardMismatch`, missing serial path, CAN discovery) |
| `connecting` | bring-up running (`open_links_with`, `Machine::start`) | `Disconnected` -> `Configured` |
| `idle` | session up, no job | `Connected`, `Configured` (motors released) or `Ready`; shown as a sub-state |
| `printing` | job `Running`, `Pausing` or `Cancelling` | `Ready` |
| `paused` | job `Paused` | `Ready`, at rest, heaters at target |
| `faulted` | machine `Faulted(reason)`; a job, if any, has ended `Failed` | as "Faults": heaters off, devices halted, motors held until `faulted-release-timeout` |
| `shutdown` | daemon is exiting, or `Machine::shutdown` was commanded | `Shutdown` (final for that session) |

Fault policy is the machine's, unchanged: the daemon adds no fault kinds
and never clears a fault by itself.

**Recover and reconnect.** `machine.recover` calls `Machine::recover`. When
it fails because a link is lost (the machine does not reattach; a new
`Machine` is needed), the client is told so and `session.reconnect` ends
the session (`Machine::shutdown`: halt, heaters off, **motors released on
every device**) and runs a new bring-up. That release is why reconnect is
never automatic after a fault (decision 6): the user chooses the moment Z
may drop. Automatic bring-up happens only with no session (`no-device`).

**What survives a device disconnect:** the process, the API connections
and subscriptions, the loaded config, the file store, the record of the
job that failed (file, executed line and byte, layer, Z, reason), the
event log (last 500), the console log. **Lost:** homing, heater targets
(off), the bed mesh and anything else held by the `Machine` value. The
telemetry tap survives but starts a new stream (new `hello`) per session,
which `kiseki-monitor` already treats as a new session.

**Daemon restart.** A fresh bring-up; devices are not reset by the host,
and `Machine::connect` reports and clears a latched `HostLost` as today.
While the daemon was down the devices' host-loss timeout (default 5 s)
released the drivers and device-side thermal safety turned the heaters
off. No job is resumed (section 5). `SIGINT`/`SIGTERM` follow the CLI's
DECIDED rule (2026-11-27): inside a job the first signal cancels it
cleanly and the daemon then exits; otherwise `Machine::halt`, heaters
off, motors kept enabled, exit; a second signal exits at once.

## 3. Commands

Three classes. The class is a property of the method, fixed in
`kiseki-api`.

| class | served by | ordering | examples |
|---|---|---|---|
| **queued** | command thread | one FIFO for all clients (bound 64; full: error `busy`); one runs at a time; the response is sent when it has finished or was refused | `gcode.run`, `machine.home`, `machine.enable`, `machine.disable`, `machine.recover`, `job.start`, `session.reconnect`, `config.reload` |
| **immediate** | intake thread | acts now, bounded time, never waits for the queue | `estop`, `job.pause`, `job.resume`, `job.cancel`, `machine.abort` (`Machine::abort`: ends the running operation), `queue.clear` (drops queued commands not yet started, each answered `cancelled`) |
| **read** | intake thread, from the published state | no machine lock on the request path | `state.get`, `subscribe`, `unsubscribe`, `files.list`, `log.get` |

**Why one queue.** `Interpreter` holds modal state (G90/G91, feed, E) and
`Machine` operations are flush points; two writers interleaving lines
would be meaningless. Readers never queue. This matches the existing
"command time" notion: the command thread *is* command time.

**Allowed by state** (anything else is refused with `state`, nothing sent
to a device):

| | config-error | no-device | connecting | idle | printing | paused | faulted | shutdown |
|---|---|---|---|---|---|---|---|---|
| reads, `subscribe` | yes | yes | yes | yes | yes | yes | yes | yes |
| `estop` | no-op | no-op | after bring-up | yes | yes | yes | no-op | no-op |
| `config.reload` | yes | yes | no | yes | no | no | yes | yes |
| `session.reconnect` | no | yes | no | yes | no | no | yes | yes |
| `gcode.run`, `machine.*` motion and heat | no | no | no | yes (machine rules apply) | no (decision 7) | no (decision 7) | no | no |
| `machine.recover` | no | no | no | yes | no | no | yes | no |
| `job.start` | no | no | no | yes | no | no | no | no |
| `job.pause` / `resume` / `cancel` | no | no | no | no | yes | yes | no | no |

**Console lines, jobs and API calls.** A console line (`gcode.run`) and a
typed call (`machine.home`) are the same queued command through the same
`Interpreter`/`Machine` path; every G-code has a typed method, as the
existing design asks. `job.start` is a queued command that occupies the
command thread until the job's final state (`Job::run` blocks there), so
nothing else queued runs during a print: in slice 1 such commands are
refused at once rather than left waiting for hours. From slice 3 the job
runner takes injected lines between its own lines and while paused
(decision 7). A job starts from a fresh `Interpreter` (as the CLI does);
the console's interpreter is replaced by the job's final one when it ends.

**Emergency stop.** `estop` = `Machine::halt("emergency stop (api)")`:
abort flag, heaters off, `halt` to every reachable device, machine
`Faulted`, motors kept enabled, release after `faulted-release-timeout`.
The same end state as a signal today (user decision 2026-11-27). It is
handled by the intake thread and never queues. Path and bound:

| step | bound |
|---|---|
| server thread reads the frame, pushes to the inbox | socket read; no lock shared with the core beyond the push |
| intake wakes | at once on a real clock (OS scheduling); 10 ms in a virtual world |
| `Machine::halt` takes the machine lock | waits for the current holder: a planning and feed pass of the motion thread or a service pass. Not measured as a worst case; slice 2 adds a counter for the longest hold and a hardware test |
| halt written per link | behind at most the one write in progress on that link (link write timeout) |
| device stops | within its motion tick |

Target (PROPOSED): halt on the wire within 100 ms of the frame's arrival
on a healthy host, asserted in virtual time (poll plus zero host cost) and
measured on hardware in slice 2. This is well inside the 1 s reaction the
user accepts for stop paths. A long blocking operation holding the lock
(a triggered homing approach holds it for the whole approach) is ended by
the abort flag first, which is why `halt` sets it before locking. `estop`
is a convenience, not the safety mechanism: a dead daemon is covered by
the devices' host-loss timeout and device-side thermal limits, and a
printer needs a hardware power cut regardless.

## 4. API

**Transports (slice 1), one protocol on both:**

| transport | framing | default | for |
|---|---|---|---|
| Unix socket | one JSON message per line | `$XDG_RUNTIME_DIR/kiseki.sock`, mode 0600 | `kiseki-cli`, scripts, later extensions in other processes |
| WebSocket | one JSON message per text frame, path `/api/ws` | `127.0.0.1:8780` (the same port serves the built web app, `web/dist`) | the web UI |

**Messages** (types in the new crate `kiseki-api`, serde, the single
source of the schema):

```
server, on connect:  {"type":"hello","api":0,"daemon":"0.1.0","printer":"trident","instance":"<random per daemon start>"}
request:             {"id":7,"method":"gcode.run","params":{"line":"G28 X"}}
response:            {"id":7,"result":{"output":["..."]}}
                     {"id":7,"error":{"code":"state","message":"printing","summary":"printing"}}
notification:        {"topic":"state","data":{...}}        (no id; only to subscribers)
```

* Error codes are a closed enum: `bad-request`, `unknown-method`, `state`,
  `refused` (a `MachineError` refusal: nothing was sent), `fault` (the
  machine faulted during the command), `busy`, `cancelled`, `not-found`,
  `io`. `message` is for people; clients branch on `code`.
* Topics: `state` (the whole state document: daemon fields of section 2,
  machine status, positions, homed axes, heaters and fans, job status,
  config summary; at most 4 per second and at once on a `summary` or job
  state change), `event` (state changes, faults, warnings, each with a
  level; the last 500 are replayed to a new subscriber), `console`
  (every `gcode.run` line from any client and its output, so two front
  ends see one console), `job` (`JobStatus` at its 250 ms interval while a
  job exists).
* Methods are `namespace.verb`: `state`, `gcode`, `machine`, `job`,
  `files`, `config`, `session`, `log`, plus `estop`, `subscribe`,
  `unsubscribe`. Slice 1 has about 15.
* **Schema from the Rust types**, as the telemetry stream does it: a Rust
  test in `kiseki-api` writes a fixture with one instance of every
  request, response, notification and error (all fields set);
  `web/src/lib/api/types.ts` is checked against the fixture by `npm run
  check` (`schema-check.ts`, the mechanism `web/README.md` describes).
* **Versioning.** `api` is an integer in the `hello`. It stays `0` (no
  compatibility promise) until a test version is tagged, the same stance
  as `PROTOCOL_VERSION`. Meanwhile: unknown fields are ignored, missing
  ones defaulted, unknown methods get `unknown-method`. A client that
  needs a method checks the `hello`'s `methods` list.
* **Access (slice 1): local only.** The Unix socket is guarded by its file
  mode. TCP binds loopback by default; a non-loopback bind needs
  `--listen ADDR` given on purpose and prints the tap's warning (no
  authentication). The WebSocket handshake **refuses a request whose
  `Origin` is not the daemon's own address** (or one named with
  `--allow-origin`): without that check any web page open in a browser on
  the same machine could connect to the loopback port and drive the
  printer. Tokens for LAN use: slice 4 (decision 8).

**Telemetry tap and `kiseki-monitor`: kept separate** (decision 5). The
tap is a high-rate diagnostic stream with its own cost guarantees and a
tool that records, replays and thins history; the user decided
(2026-11-28) that the monitor is a separate tool and that the host
renders nothing. The daemon therefore:

* starts the existing tap (`--telemetry[=PATH|ADDR:PORT]`, same socket,
  same format) and gives it the job source, exactly as `kiseki-cli print`
  does. One change in `kiseki-machine/src/telemetry.rs`: a bound tap
  outlives a session and is pointed at the next `Machine`;
* does **not** forward snapshots or hold history. `kiseki-monitor` stays
  as it is and connects to the tap;
* publishes its own low-rate `state` topic for control front ends. The
  overlap (state, job, heaters) is small and intended: a control page
  must not depend on a diagnostic stream whose fields change at will.

The web app then has two data sources: the daemon (`/api/ws`, control)
and, for the monitor page, `kiseki-monitor --web` (`/ws`, `/history`).
The daemon serves the app's files; the monitor page takes the monitor's
address from a setting (default: same host, port 8765). The HTTP and
static-file code moves from `kiseki-monitor/src/web.rs` into a small
shared crate, `kiseki-httpd`. One front door for both is slice 4.

## 5. Jobs

* **Files.** One flat directory, `<data>/gcode/` (`--data DIR`, default
  `$XDG_DATA_HOME/kiseki/<printer>/`). Slice 1: `files.list` and
  `job.start {"file": NAME}` only; files get there by `scp` or a slicer's
  output folder. Slice 3: upload (`PUT /api/files/NAME` on the TCP port,
  written to a temporary name and renamed), `files.delete`, a size cap.
  Names are single path components (no separators, no `..`, no leading
  dot); nothing outside the directory is ever opened.
* **Run.** `job.start` runs on the command thread: enable if needed (the
  CLI's `ensure_enabled`), `Job::open`, keep the `JobHandle` for the
  intake thread and the tap, `Job::run(&machine, on_status)`. Pause,
  resume and cancel are the handle's flags, with the behaviour and bounds
  of "Print jobs" in host-architecture.md unchanged. One job at a time; no
  queue.
* **Progress.** `JobStatus` on the `job` topic and inside `state`; the
  final `JobReport` (state, reason, counts, times, the last 200 output
  lines) is kept as `last_job` until the next start.
* **Restart mid-print: no resume.** From slice 3 the daemon keeps a
  journal (`<data>/job.json`, rewritten atomically on every job state
  change and layer change, not on a timer, to spare SD cards). At start a
  journal that says "running" becomes `last_job` with state
  `interrupted` (file, executed line and byte, layer, Z) and a `warn`
  event; the machine comes up as after any start (motors released,
  heaters off). Resuming from that point is a separate feature (bean
  when wanted). Slice 1 keeps nothing on disk.

## 6. Config

* **Load.** `--config FILE [--boards DIR]`, read with
  `kiseki_config::PrinterConfig::load` at start. A config that does not
  load leaves the daemon up in `config-error`: the diagnostics (file,
  line, column, message, suggestion, as `kiseki-kdl` produces them) are
  in `state.config.errors` and in the log, so a front end can show them.
* **Reload.** `config.reload` (queued; also `SIGHUP`): parse and validate
  the files again, which is pure. Invalid: the error list is the
  response, the running session is untouched. Valid and equal to the
  running config: no-op. Valid and different: refused during a job;
  otherwise the session is ended (`Machine::shutdown`, motors released,
  heaters off, homing lost) and brought up with the new config, because
  `Machine` takes its config by value and has no live changes. The
  response says which of these happened.
* **Not in this proposal:** live-changeable settings, overlays written by
  the host, configuring from a blank config through the API (config.md,
  "Ownership" and "Configuring through the API"). Calibration commands
  keep printing the config text to paste, as today.

## 7. Seams for extensions and macros

Only where they attach; their design is not part of this proposal.

| seam | where | what attaches |
|---|---|---|
| **G-code dispatch** | the command thread's line handler, before `Interpreter::execute`: today the unknown-command policy decides; the daemon puts a lookup table in front of it | macros and extension-declared commands; they expand to queued commands on the same thread, so they see state between commands (config.md, "Incremental evaluation") |
| **API namespaces** | the `namespace.verb` method table in the intake | an extension registers methods under its own namespace; each is declared queued, immediate or read |
| **State document** | a reserved `ext` map in `state`, keyed by extension name | extension-published state; the generic object model of the older design grows from here when it is needed |
| **In-process callers** | `DaemonHandle` | a Python interpreter thread or a native extension is a participant thread that submits commands exactly as the intake does: command time only, never the motion thread |

## 8. Testing

* **Core, virtual time.** `Daemon::spawn(clock, options)` takes a *link
  source*: real (`open_links_with`) or simulated (`SimPrinter::spawn`,
  feature `sim`, as `kiseki-cli --sim`). Tests create a `World`, spawn the
  daemon in it and drive it through `DaemonHandle` from the test thread (a
  participant): no sockets, no real time, deterministic. Planned
  scenarios: bring-up to `idle`; console home and move; start, pause,
  resume, cancel a print; `estop` mid-move with the halt time asserted;
  a muted device -> `faulted` -> `recover` refused -> `session.reconnect`;
  devices absent at start then present; config reload valid, invalid,
  during a job; two clients interleaving console lines; same seed twice
  gives the same event log.
* **Server, real time, small.** Codec and framing unit tests; the Origin
  check; one smoke test over a real Unix socket against a real-time
  simulated printer (a few seconds). A slow or dead client must not delay
  the core (outbound queue test).
* **Schema.** The fixture test of section 4, and `npm run check` in `web/`.
* **By hand.** `kiseki-daemon --config printers/<x>.kdl --sim` runs a
  virtual-time printer **paced at 1x by default** (`--pace N`,
  `--realtime` as the CLI): an unpaced idle world would spin through
  virtual time. Real devices: every claim goes into
  `docs/hardware-test-queue.md` with slice 2.

## 9. Build plan

New crates: `kiseki-api` (wire types, no I/O), `kiseki-daemon` (lib +
`kiseki-daemon` binary), `kiseki-httpd` (HTTP upgrade and static files,
moved out of the monitor). Sizes are rough lines of Rust or TypeScript
including tests.

| slice | content | crates touched | size |
|---|---|---|---|
| **1. Smallest daemon, simulator** | core (session, command queue, intake, publisher), state document, `gcode.run`, `machine.home/enable/disable/recover`, `job.start/pause/resume/cancel` from a file in the data directory, `estop`, topics `state`/`event`/`console`/`job`; Unix socket and WebSocket servers with the Origin check; the tap started as today; `kiseki-cli --daemon [SOCK] status\|gcode\|print\|pause\|resume\|cancel\|estop`; web route `#/control` (state, console, start/pause/cancel, stop button); virtual-time tests | new `kiseki-api` (600), `kiseki-daemon` (2800), `kiseki-httpd` (400, mostly moved); `kiseki-machine` telemetry (tap across sessions, 80); `kiseki-monitor` (uses `kiseki-httpd`); `kiseki-cli` (350); `web/` (900) | about 5000 |
| **2. Real devices and lifecycle** | bring-up retry in `no-device`, `session.reconnect`, config reload and `SIGHUP`, signals, real-time priority as the CLI, longest machine-lock hold counter, estop latency test; systemd unit example; hardware test entries (bring-up, estop latency, unplug and reconnect, daemon kill) | `kiseki-daemon` (900), `kiseki-machine` (100), docs, `docs/hardware-test-queue.md` | about 1200 |
| **3. Files and console during a print** | upload/delete, job journal and `interrupted`, `Job` line injection (console lines between job lines and while paused), immediate heater and fan changes during a print | `kiseki-daemon` (700), `kiseki-gcode` job (300), `kiseki-api` (150), `web/` (500) | about 1700 |
| **4. One front door, remote access** | token authentication for non-loopback binds, the monitor's stream reachable through the daemon's port (proxy or attach, to be designed then), full control page (jog, temperatures, homing, files) | `kiseki-daemon`, `kiseki-httpd`, `kiseki-monitor`, `web/` | about 2500 |
| **5. Seams made real** | G-code dispatch table (first user: G-code macros once the expression language is decided), `ext` state, API namespace registration, host-written config overlays for calibration results | `kiseki-daemon`, `kiseki-gcode`, `kiseki-config` | own proposal first |

Slice 1 lands as two branches to keep them small: `kiseki-httpd` moved out
of the monitor with no behaviour change (shared foundation, first), then
the daemon.

## 10. Decisions needed from the user

All eight were decided on 2026-11-30 as recommended: (a) in every case.

1. **Concurrency model.** (a) OS threads on `kiseki-time`, synchronous
   sockets, no async runtime; (b) an async runtime for the server layer
   only, core on threads; (c) async throughout. **Recommend (a):** the
   machine API is blocking, virtual-time tests need every wait on the
   `Clock`, and clippy cannot police a runtime's timers.
2. **Wire format and transports.** (a) own small JSON envelope
   (`id`/`method`/`params`, `topic`/`data`) over a Unix socket (lines) and
   a loopback WebSocket; (b) strict JSON-RPC 2.0; (c) a binary format.
   **Recommend (a):** readable, typed from Rust with the fixture check the
   web app already has; JSON-RPC's batch and notification rules add
   nothing we need.
3. **API shape for the first slices.** (a) typed methods and one typed
   state document, the generic object model deferred to the extension
   work; (b) the generic object tree first. **Recommend (a):** nothing
   needs the tree until extensions publish state; a reserved `ext` map
   keeps the door open.
4. **Files and the single job in the daemon core.** (a) a minimal flat
   file store and one job at a time are core; job queue, history and
   webcams stay out; (b) keep all of it out of core as the older design
   says, the daemon only runs a host path it is given. **Recommend (a):**
   a front end cannot start a print without it, and it is about 300
   lines.
5. **Telemetry tap and `kiseki-monitor`.** (a) keep both as they are, the
   daemon starts the tap and has its own low-rate `state` topic; (b)
   absorb the monitor's history and WebSocket into the daemon; (c) forward
   tap records over the daemon API without history. **Recommend (a):** it
   keeps the 2026-11-28 decision (separate tool, host renders nothing) and
   the tap's cost guarantees; a single front door can come in slice 4.
6. **Nothing is re-energised or released without the user.** (a)
   automatic bring-up only while there is no session; after a fault
   `recover` and `reconnect` are explicit; a print interrupted by a
   daemon restart is reported, never resumed; (b) reconnect
   automatically after a link loss; (c) also offer resume after restart.
   **Recommend (a):** a reconnect releases every motor (Z may drop) and a
   resume needs position recovery that does not exist.
7. **Console G-code during a print.** (a) refused in slices 1 and 2
   (pause, resume, cancel and stop work); from slice 3 lines are injected
   between job lines and while paused; (b) run console lines concurrently
   with the job; (c) refuse for good. **Recommend (a):** one interpreter
   has one modal state; injection keeps a defined order.
8. **Network access.** (a) slice 1 is local only: Unix socket by file
   mode, loopback TCP with an Origin check, a non-loopback bind only on
   purpose with a warning; tokens in slice 4; (b) token authentication
   from slice 1. **Recommend (a):** the same stance as the tap today;
   remote use through an ssh forward meanwhile.

Smaller choices made here and open to change without a decision round
(`impl` once built): the names (`kiseki-daemon`, `kiseki-api`,
`kiseki-httpd`, socket path, port 8780), the 10 ms intake poll, queue
bound 64, state rate 4 Hz, event log 500, estop = `Machine::halt` (the
signal rule), signals as the CLI.

## 11. Where this differs from the older DESIGN text

The older text is left in place; this list says what would change.

| older text | this proposal |
|---|---|
| extensions-and-api.md: "File storage, job queue ... out of core scope" | a minimal file store and a single job are in the daemon (decision 4); queue, history, webcams stay out |
| extensions-and-api.md, host-architecture.md "Object model": state published generically as an object tree | a typed state document first; the tree is deferred (decision 3) |
| extensions-and-api.md: two declared API layers, core (Python and Rust) and front end | slices 1 to 4 have one Rust core API (`DaemonHandle`) and the wire API as its direct image, declared in `kiseki-api`; a separately designed front-end layer waits for extensions |
| extensions-and-api.md, host-architecture.md "Builds": Python required on the host | not contradicted, not built: the daemon of slices 1 to 4 is Python-free; Python gets its own proposal |
| host-architecture.md "Supervisor and faults": "on host restart, firmware resets" | the code does not reset devices: `Machine::connect` reads and clears latched faults; the daemon follows the code |
| host-architecture.md "Supervisor and faults": which faults pause the job is OPEN | unchanged from the code: every machine fault ends the job `Failed`; no fault pauses |
| host-architecture.md OPEN: whether the daemon keeps the synchronous `Client` | yes; the daemon adds no planner-side thread on a device link, everything goes through `Machine` |
| extensions-and-api.md: front-end wire format OPEN | JSON envelope (decision 2) |
| config.md "Configuring through the API" | not addressed; file reload only (section 6) |
| monitor.md: "Control: the tap is read-only; pause/cancel stay on the CLI" | still true of the tap; control moves to the daemon API |

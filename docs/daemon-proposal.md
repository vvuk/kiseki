# Host daemon proposal

> For the proposed extension to §16's during-job console allow-list, see
> [Named heater commands](std-heater-macros-proposal.md). Injected waits remain refused.

> The host binaries are being restructured (`docs/binaries-proposal.md`, ksk-jlr9, user decisions 2026-12-03): `kiseki-daemon` becomes `ks-printer` with one-shot subcommands, `ks` becomes the client only. Where that proposal differs from this text (its section 10), it wins once accepted; this text is not edited.

Status: **ACCEPTED; slice 1 built on the simulator, slice 2 (real
devices) built and tested on the simulator and over a pty only**
(2026-11-30, bean ksk-a7ay epic; slice 1 ksk-7chf; slice 2 ksk-dbvq,
2026-12-01). The user confirmed the eight decisions of section 10 as
recommended on 2026-11-30 (DECIDED rows 1 to 8 under "Host daemon" in
[decisions.md](decisions.md)); everything else here is PROPOSED or OPEN as
its row there says. Section 12 says what slice 1 built, section 13 what
slice 2 built, each with its differences from sections 1 to 9; slices 3 to
5 are not built (beans ksk-12l3, ksk-htax, ksk-u9b3). Nothing here has run
against a real device: hardware tests hwtest 196 to 201. The daemon wraps code that exists (`kiseki-machine`,
`kiseki-gcode::job`, the telemetry tap) and adds no motion, thermal or
protocol behaviour.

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
event log (last 500, bounded in bytes), the console log. **Lost:** homing, heater targets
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

Four classes. The class is a property of the method, fixed in
`kiseki-api`.

| class | served by | ordering | examples |
|---|---|---|---|
| **queued** | command thread | one FIFO for all clients (bound 64; full: error `busy`); one runs at a time; the response is sent when it has finished or was refused | `gcode.run`, `machine.home`, `machine.enable`, `machine.disable`, `machine.recover`, `job.start`, `session.reconnect`, `config.reload` |
| **immediate** | intake thread | acts now, bounded time, never waits for the queue | `estop`, `job.pause`, `job.resume`, `job.cancel`, `machine.abort` (`Machine::abort`: ends the running operation), `queue.clear` (drops queued commands not yet started, each answered `cancelled`) |
| **action** | outputs: the `daemon-actions` thread (its own FIFO, bound 16; full: `busy`); cells: the intake thread | apart from every G-code stream: never waits for the queue, a running command or a job's lines; an output waits only while an operation holds the machine lock (a homing, `probe.at`, Z tilt, bed mesh, eddy sweep); answered when applied, with one `console` entry each and an `info` event per change | `fan.set`, `heater.set_target` (K-683), `gcode_offset.set`/`adjust`, `factors.set` (K-685) |
| **read** | intake thread, from the published state | no machine lock on the request path | `state.get`, `subscribe`, `unsubscribe`, `files.list`, `log.get` |

The action class is
[explicit-actions-proposal.md](explicit-actions-proposal.md) (decided
2026-12-12); slice 1 (K-683) built the output actions and the console
entries, slice 2 (K-685) the speed and flow factors as a shared cell with
`factors.set`. The actions thread is a daemon
thread like the others (its failure halts the machine and ends the
daemon); it holds no daemon lock while it waits for the machine lock
(the lock order below).

**The intake never takes the machine lock** (K-705). It serves `estop`,
and a machine operation holds that lock for its whole length (a homing,
Z tilt, bed mesh, `probe.at`, an eddy sweep). So no immediate or read
arm calls `Machine::state()`, `status()`, `fans()` or
`eddy_probe_session()`, or waits in `refresh(true, ..)`: an arm reads the
published snapshot and `live`, and publishes a change of the daemon's own
(the G-code offset, an excluded object, the queue) with
`refresh(false, ..)` or a publisher kick. A console line refused on the
intake (the job ended or its inbox is full, or `estop`/`queue.clear`
cancels it) is answered without a look at the machine. The one exception
is `estop` itself: `Machine::halt` ends the holder on the abort flag and
takes the lock ahead of everyone, and the answer's `refresh(true, ..)`
follows the halt. Nor does the intake wait on the machine lock through
another thread (K-782): the machine lock comes before every daemon `std`
lock and every job handle lock (`status`, `inbox`, the object cell): a
thread may take those while it holds the machine lock, and none waits
for the machine lock while holding one (`live`, `eddy`, `published`,
`clients`, `queue`, ... are examples, not the list); it reads the
machine first, or copies what it needs out of the lock and releases it
before. The rule is written on `intake` in
`crates/kiseki-printer/src/core.rs`.

**Why one queue.** `Interpreter` holds modal state (G90/G91, feed, E) and
`Machine` operations are flush points; two writers interleaving lines
would be meaningless. Readers never queue. This matches the existing
"command time" notion: the command thread *is* command time.

**Allowed by state** (an eddy calibration session adds rows: [eddy-calibration-daemon-proposal.md](eddy-calibration-daemon-proposal.md) 5.4, proposal) (anything else is refused with `state`, nothing sent
to a device):

| | config-error | no-device | connecting | idle | printing | paused | faulted | shutdown |
|---|---|---|---|---|---|---|---|---|
| reads, `subscribe` | yes | yes | yes | yes | yes | yes | yes | yes |
| `estop` | latch only (no machine) | latch only (no machine) | after bring-up | yes | yes | yes | yes (halts again) | yes (the machine ignores it) |
| `config.reload` | yes | yes | no | yes | no | no | yes | yes |
| `session.reconnect` | no | yes | no | yes | no | no | yes | yes |
| `gcode.run`, `machine.*` motion and heat | no | no | no | yes (machine rules apply) | `machine.*` no; `gcode.run` given to the job (decision 7, section 16) | as printing | no | no |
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
(decision 7; as built: section 16). A job starts from a fresh `Interpreter` (as the CLI does);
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
| Unix socket | one JSON message per line | `$XDG_RUNTIME_DIR/kiseki.sock`, mode 0600 | `ks`, scripts, later extensions in other processes |
| WebSocket | one JSON message per text frame, path `/api/ws` | `127.0.0.1:8780` (the same port serves the built web app, `web/dist`) | the web UI |

**Messages** (types in the new crate `kiseki-api`, serde, the single
source of the schema):

```
server, on connect:  {"type":"hello","api":0,"daemon":"0.1.0","printer":"trident","instance":"<random per daemon start>"}
request:             {"id":7,"method":"gcode.run","params":{"line":"G28 X"}}
response:            {"id":7,"result":{"output":["..."]}}
                     {"id":7,"error":{"code":"state","message":"printing","summary":"printing"}}
notification:        {"topic":"state","data":{...}}        (no id; only to subscribers)  (retired, see api-object-model-proposal.md section 9)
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
  same format) and gives it the job source, exactly as `ks print`
  does. One change in `kiseki-machine/src/telemetry.rs`: a bound tap
  outlives a session and is pointed at the next `Machine`;
* does **not** forward snapshots or hold history. `kiseki-monitor` stays
  as it is and connects to the tap;
* publishes its own low-rate `state` topic for control front ends. The
  overlap (state, job, heaters) is small and intended: a control page
  must not depend on a diagnostic stream whose fields change at will.
  (the `state` topic is retired; see api-object-model-proposal.md section 9)

The web app then has two data sources: the daemon (`/api/ws`, control)
and, for the monitor page, `kiseki-monitor --web` (`/ws`, `/history`).
The daemon serves the app's files; the monitor page takes the monitor's
address from a setting (default: same host, port 8765). The HTTP and
static-file code moves from `kiseki-monitor/src/web.rs` into a small
shared crate, `kiseki-httpd`. One front door for both is slice 4
(designed, accepted 2026-12-06: [daemon-front-door-proposal.md](daemon-front-door-proposal.md)).

## 5. Jobs

* **Files.** One flat directory, `<data>/gcode/` (`--data DIR`, default
  `$XDG_DATA_HOME/kiseki/<printer>/`). Slice 1: `files.list` and
  `job.start {"file": NAME}` only (since the macros of extensions slice
  1 also `job.start {"run": "MACRO KEY=VALUE..."}`: one macro call as the
  job, its `PROGRESS` the progress); files get there by `scp` or a slicer's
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

* **Load.** `--config FILE [--board-dir DIR]... [--include-dir DIR]...`, read with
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

> Designed in [extensions-proposal.md](extensions-proposal.md) (PROPOSED,
> 2026-12-03); its section 11 says where it differs from this section.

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
  feature `sim`, as `ks --sim`). Tests create a `World`, spawn the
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
* **By hand.** `kiseki-daemon --config configs/printers/<x>.kdl --sim` runs a
  virtual-time printer **paced at 1x by default** (`--sim-pace N`,
  `--sim-realtime` as the CLI): an unpaced idle world would spin through
  virtual time. Real devices: every claim gets an hwtest
  bean with slice 2.

## 9. Build plan

New crates: `kiseki-api` (wire types, no I/O), `kiseki-daemon` (lib +
`kiseki-daemon` binary), `kiseki-httpd` (HTTP upgrade and static files,
moved out of the monitor). Sizes are rough lines of Rust or TypeScript
including tests.

| slice | content | crates touched | size |
|---|---|---|---|
| **1. Smallest daemon, simulator** | core (session, command queue, intake, publisher), state document, `gcode.run`, `machine.home/enable/disable/recover`, `job.start/pause/resume/cancel` from a file in the data directory, `estop`, topics `state`/`event`/`console`/`job`; Unix socket and WebSocket servers with the Origin check; the tap started as today; `ks --daemon [SOCK] status\|gcode\|print\|pause\|resume\|cancel\|estop`; web route `#/control` (state, console, start/pause/cancel, stop button); virtual-time tests | new `kiseki-api` (600), `kiseki-daemon` (2800), `kiseki-httpd` (400, mostly moved); `kiseki-machine` telemetry (tap across sessions, 80); `kiseki-monitor` (uses `kiseki-httpd`); `kiseki-cli` (350); `web/` (900) | about 5000 |
| **2. Real devices and lifecycle** | bring-up retry in `no-device`, `session.reconnect`, config reload and `SIGHUP`, signals, real-time priority as the CLI, longest machine-lock hold counter, estop latency test; systemd unit example; hardware test entries (bring-up, estop latency, unplug and reconnect, daemon kill) | `kiseki-daemon` (900), `kiseki-machine` (100), docs, `docs/hardware-test-queue.md` | about 1200 |
| **3. Files and console during a print** | upload/delete, job journal and `interrupted`, `Job` line injection (console lines between job lines and while paused), immediate heater and fan changes during a print | `kiseki-daemon` (700), `kiseki-gcode` job (300), `kiseki-api` (150), `web/` (500) | about 1700 |
| **4. One front door, remote access** | token authentication for non-loopback binds, the monitor's stream reachable through the daemon's port (proxy or attach, to be designed then), full control page (jog, temperatures, homing, files); re-planned 2026-12-06 with the API object model first: [api-object-model-proposal.md](api-object-model-proposal.md), [daemon-front-door-proposal.md](daemon-front-door-proposal.md) (design accepted 2026-12-06, not built) | `kiseki-daemon`, `kiseki-httpd`, `kiseki-monitor`, `web/` | about 2500 |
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
   (Revisited 2026-12-06 at the user's request:
   [api-object-model-proposal.md](api-object-model-proposal.md) proposes
   the object model now; DECIDED by the user 2026-12-06, its decision 1.)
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

## 12. Slice 1 as built (2026-11-30, ksk-7chf)

(Since slice 4's OM1, 2026-12-07, the publisher builds an object model
first and the state document is a view of it; `objects.*` and the
`objects` topic read the model:
[api-object-model-proposal.md](api-object-model-proposal.md) section 9.)

Crates: `kiseki-api` (wire types, fixture), `kiseki-daemon` (`core`,
`server`, `files`, the `kiseki-daemon` binary), `kiseki-httpd` (moved out
of the monitor). Clients: `ks --daemon [SOCK] ...`
(`crates/kiseki-cli/src/daemon_cmd.rs`) and the web route `#/control`.
User guide: [user/06-running-kiseki.md](user/06-running-kiseki.md).

**Threads as built** (`crates/kiseki-daemon/src/core.rs`):

| thread | kind | does |
|---|---|---|
| `daemon-command` | participant | bring-up through the link source, then the queue (bound 64) one command at a time; owns the console `Interpreter`, runs `Job::run`; at shutdown shuts the machine down and closes the link source |
| `daemon-intake` | participant, 10 ms deadline | parses, answers reads from the published document, runs `estop` and job pause/resume/cancel, queues the rest |
| `daemon-publisher` | daemon participant | `Shared::refresh(false)` every 250 ms and on a kick; never waits for the machine lock |
| server (`server.rs`) | plain OS threads, real time | Unix socket: acceptor, reader and writer per connection; TCP: acceptor, one thread per connection (WebSocket read with a 20 ms poll between writes); at most 64 connections |

**The state document** is assembled by `Shared::refresh` from two parts:

* the daemon's own state (session, queue with the running command, job,
  last job), always as it is at that moment;
* the last look at the machine (`machine`, `heaters`, `fans`), with its
  age in `machine_age_s`.

The publisher takes its look only if the machine lock is free
(`Machine::try_status`, an additive hook in `kiseki-machine`); when an
operation holds the lock it publishes with the previous look. So the
document is at most 250 ms old (plus a client's own poll) whatever the
command thread does, and shows `queue.running` from the kick at a
command's start; its machine part is as old as the lock has been held: a
homing approach holds it for the whole approach (1.5 s old in the test
`the_state_document_advances_during_homing_and_moves`), a queued move
does not (0 s there). The command thread after each command and the
intake after an `estop` refresh with a waiting look, so an answer never
precedes the state it caused. Nothing that decides whether the machine is
halted reads the published document: the summary is used for refusal
messages and for letting a queued command through to the command thread,
which makes the precise check with `Machine::state`. The summary has one
rule (`Shared::summary_of`), used for the document and for refusals
alike: a machine fault first, then the job, and `printing` from the
moment a `job.start` is accepted.

**The emergency stop is a latch.** `estop`, on the intake thread, in this
order:

1. Sets the latch and counts the stop (`Live::latched`, `estop_seq`),
   under the lock that also makes a new machine or a new job visible.
2. Empties the command queue: every command waiting there is answered
   `cancelled` ("cancelled by an emergency stop"); the answer's `dropped`
   is their number. Only the intake queues, so nothing slips in behind.
3. Calls `Machine::halt("emergency stop (api)")` whenever a machine
   exists, also when it is already faulted (idempotent: heaters-off and
   the halts are sent again; the first fault reason and its release timer
   stay). It never looks at the published state. During bring-up there is
   no machine yet: the answer says `pending`, and bring-up halts the
   machine under the lock that makes it visible.

While the latch is set:

* The intake refuses every queued command except `machine.recover`
  (`state`, summary `faulted`, "an emergency stop is latched").
* A command the command thread had already taken from the queue compares
  the stop count it was accepted under with the current one before it
  starts, and is answered `cancelled` if a stop came in between. A
  `job.start` checks again under the lock that publishes its job.
* The machine's recover gate is shut (`Machine::set_recover_gate`, an
  additive hook in `kiseki-machine`, asked by `Machine::recover` under
  the machine lock): no recover clears the fault, whether it comes from
  the API, from `M999` on the console or from `M999` in a job file
  (`RecoverRefused`).

**The latch is cleared only by a `machine.recover` that was requested
after the latest `estop` and succeeded.** The command thread opens the
gate for exactly that command (`recover_permit`) and the next stop shuts
it again. A stop racing a recover therefore ends halted at every instant:

| the stop arrives | what happens |
|---|---|
| while the recover waits in the queue | the recover is dropped with the queue (`cancelled`) |
| after it was taken, before the machine's gate | `cancelled` if the command had not started (its stop count is stale); past that check the gate is shut: `fault`, "recover refused" |
| after the gate, while `Machine::recover` holds the machine lock | the recover sees the halt pending at its next device request (it checks between every request and before its alignment move) and ends there, machine still Faulted: `fault`, "machine faulted: emergency stop (api)"; or its alignment move ends on the abort flag: `fault`, "aborted"; or it had just finished: `fault`, "overtaken by an emergency stop". The halt runs next in every case |
| after the recover finished | an ordinary stop of a ready machine; the latch is set again |

In the third row the machine is `ready` between the end of the recover
and the halt that is already waiting for the lock; nothing can run in
that gap (the queue is empty and the intake, which is inside `halt`,
queues nothing), and a recover does not enable motors or set heater
targets. Other commands in flight when a stop arrives (enable, a move,
homing, a job) end faulted either because the halt's abort flag stops
them or because the halt follows them; none of them can clear a fault.

**How long `estop` waits.** `Machine::halt` needs the machine lock. The
rule that bounds the wait lives in `kiseki-machine`
([host-architecture.md](host-architecture.md), "Halt and exit paths"):
`halt` first raises a halt-pending marker that nothing but the halt
itself lowers, then the abort flag, then takes the machine lock ahead of
every other caller (`kiseki_time::Lock::lock_urgent`). So the halt runs
as soon as the operation holding the lock, if any, has ended; no
following operation (a job's next line, a queued command, the command
thread's next call after the stop-count check) can take the lock first,
and one that already has it is refused at its start (`begin_op`) or ends
on the abort flag, which no clear can lower while the marker is raised.
Per holder, the wait is:

| the lock holder | ends at | bound on the simulator |
|---|---|---|
| a move's supervision, a homing approach, homing/mesh/z-tilt stages, probing | the abort flag, at its next poll | a supervision pass (about 1 ms) |
| `enable` | the abort flag, before each driver is energised and every 20 ms of the settle wait | one device round trip, or 20 ms |
| `recover` | the marker, between every device request and before its alignment move (which ends on the abort flag) | one device round trip; one request timeout (0.5 s) if a device does not answer |
| a heat wait, a dwell, queued motion | not a holder: the lock is free between their polls; queued motion ends on the abort flag | none |
| a short entry (`M104`, a fan, a status) | its own end | microseconds |

While the intake is inside `halt` it answers nothing else.

**Repeated stops.** Every `estop` (or SIGUSR1) latches again and halts
again: `halt` is idempotent (the heaters-off and device halts are sent
again; the machine keeps its first fault reason), and a `recover`
requested before the latest stop does not clear the latch. While stops
keep arriving back to back, each waits with `lock_urgent`, so ordinary
lockers (the publisher's look, a `recover`) wait until they stop
arriving: the published machine part ages (`machine_age_s`) and a
`recover` is served once the stops have run. Accepted: the machine is
being stopped.

**SIGUSR1** (DECIDED 2026-11-30, user): an emergency stop from outside
the API, the daemon left running. It is exactly an API `estop` (latch,
queue drained with `cancelled`, `Machine::halt` with the reason
`emergency stop (signal)`; during bring-up remembered and applied once
the machine exists, then with the API's reason `emergency stop (api)`; cleared only by a `machine.recover` requested
afterwards). The signal handler (signal-hook's) only writes a byte to a
pipe; the daemon's `signals` thread reads it and calls
`DaemonHandle::estop_from_signal`, which puts the stop in the intake's
inbox outside every per-client bound and never blocks; the intake runs
it as it runs an `estop`, not behind the command queue. No socket is
involved, so it works when every connection is taken or the sockets are
unreachable. A signal before the daemon object exists is kept and
applied right after it is spawned. Repeated signals before the intake
takes the first are one stop; later ones are further, harmless stops.
SIGINT/SIGTERM keep the shutdown below. Tests: `a_signal_estop_is_an_api_estop`,
`a_signal_estop_during_bring_up_halts_once_the_machine_exists` (virtual
time, the same entry point), `sigusr1_stops_the_machine_and_the_daemon_keeps_serving`
(a real `kiseki-daemon --sim` process, `kill -USR1`, observed over the
socket).

**API surface (14 methods, `api` 0):**

| method | class | result | notes |
|---|---|---|---|
| `state.get` | read | `StateDoc` | the last published document (with `diagnostics` since ksk-5mvm, section 17) |
| `subscribe`, `unsubscribe` `{topics}` | read | `{topics}` | a new `event` subscriber gets the kept log (500), a new `console` subscriber the kept log (200), a new `job` subscriber the running job's status (`state` retired, see api-object-model-proposal.md section 9) |
| (event) `thermal: ...` | — | `warn` event | added by the binaries slice 6 gap round (`docs/binaries-proposal.md` section 24): a thermal warning that is not a fault (a temperature sensor failing or reading again, a `cool` fan at its fault duty), drained by the publisher after each refresh without waiting for the machine lock, one event per change (PROPOSED) |
| `files.list` | read | `{dir, files[{name,size}]}` | regular files `*.gcode`, `*.gco`, `*.g`; symbolic links are not listed or opened |
| `gcode.run` `{line}` | queued | `{output, machine}` | answered when the line's motion has ended (`Machine::wait_idle`) |
| `gcode.batch` `{lines, stats}` | queued | `{lines, output[{line,text}], failed, stats, machine}` | added by binaries slice 2 (`docs/binaries-proposal.md` section 16): lines with lookahead across them, one wait at the end; refused while a job prints or is paused |
| `machine.endstops` | queued | `{endstops[{axis,device,input,pull,pull_from_config,external_pull,floating,level_high,triggered}], output}` | added by binaries slice 3 (`docs/binaries-proposal.md` section 17): read now, no motion |
| `heater.calibrate` `{heater, target, fan?}` | queued | `{heater, model{gain,time_constant,dead_time,fan_loss,ambient}, rms, seconds, samples, config_text, output}` | slice 3: several minutes, heater energised, `progress` events; `machine.abort` ends it with the heater off (no fault), `estop` through the halt |
| `probe.at` `{x, y}` | queued | `{nozzle, probe, z, samples, spread, kind, output, machine}` | slice 3: one switch-probe measurement, X/Y/Z homed; since ksk-owpg either probe kind (`kind` `"switch"`/`"eddy"`), `z` the bed surface Z from the homing point (host-architecture.md "Probe at a point") |
| `mesh.get` | read | `{mesh, age_s}` | slice 3: the bed mesh from the last look at the machine (`null`: none) |
| `macros.list` | read | `{macros: [{name, description, visible, group, params: [{name, type, default, min, max}]}]}` | extensions slice 1: the config's G-code macros by name, hidden ones included (`visible: false`); defaults as written, min/max as decimal text |
| `machine.home` `{axes}`, `machine.enable`, `machine.disable`, `machine.recover` | queued | `{output, machine}` | the same `Interpreter` path as G28, M17, M84, M999 |
| `job.start` `{file}` | queued | `{file, total_bytes, total_lines}` | enables the motors if released; answered when the job has started |
| `job.pause`, `job.resume`, `job.cancel` | immediate | `{}` | the `JobHandle` flags; answered from what was asked of the job so far, not from the runner's status (which follows up to 100 ms later): a resume right after a pause is taken, a pause or resume after a cancel is refused "cancelling", a second cancel is accepted; refused `state` when there is nothing to act on |
| `job.objects` | read | `{objects: [{name, center, polygon, excluded, current}], bed}` | the running job's labelled objects (`docs/exclude-object-proposal.md` section 15); refused `state` without a job |
| `job.exclude_object` `{name}` | immediate | `{}` | `JobHandle::exclude_object`, the rules of the G-code `EXCLUDE_OBJECT`; refused `state` with the reason |
| `estop` | immediate | `{halted, pending, dropped}` | the latch above; `halted` whenever a machine exists |

Topics `state`, `event`, `console`, `job` as in section 4. Errors as in
section 4; a request without a readable `id` is answered with `"id":null`.

**Differences from sections 1 to 9** (each is `impl` or, since the user accepted slice 1 as built on 2026-11-30, DECIDED in
[decisions.md](decisions.md)):

| proposal | built |
|---|---|
| link source real or simulated | simulator only: the binary refuses to start without `--sim`; `LinkSource` is a closure so slice 2 adds the real one without touching the core |
| `job.start` answered at the job's final state | answered when the job has started (file open, motors enabled); progress on `job`, the end in `last_job` and `event` |
| commands queued behind a `job.start` wait or are refused | refused: once a `job.start` is queued nothing else queues until the job has ended |
| `estop` while `connecting`: "after bring-up" | the latch is set (`pending: true` in the answer); the machine is halted as soon as it exists |
| `estop` while faulted or shut down: no-op | always `Machine::halt` when a machine exists (idempotent; a shut-down machine ignores it); never decided from the published state |
| `estop` and the queue: not specified (`queue.clear` separate) | an `estop` cancels every queued command and latches: only a `machine.recover` requested afterwards clears it |
| the publisher takes one short look at the machine | only if the machine lock is free; otherwise the document carries the previous look and its age (`machine_age_s`) |
| `machine.abort`, `queue.clear`, `log.get`, `config.reload` | not built in slice 1 or 2 (bean ksk-2j7t); built since: section 14 |
| `no-device`: bring-up retried every 2 s | one bring-up at start, not retried (slice 2) |
| `config-error` | built: a config that does not load leaves the API up with the diagnostics |
| the tap survives a session change (`telemetry.rs`) | no change to `kiseki-machine`: there is one session per daemon run, the tap (`--telemetry`) is started on it as `ks print` does |
| signals follow the CLI rule | simulator: a signal cancels a running job, shuts the simulated machine down and removes the socket; the CLI rule for real devices is slice 2 |
| `state` at most 4 per second | sent when it changed, at most every 250 ms, at once on a summary or job state change |
| `console` topic | carries `gcode.run` lines; now replayed (last 200) to a new subscriber (see api-object-model-proposal.md section 9) |
| one WebSocket thread pair per connection | one thread per WebSocket (`tungstenite` cannot be split): outbound messages wait up to 20 ms |
| WebSocket `Origin` equal to the daemon's own address | compared as text with the local address of the connection itself (the address the browser reached the daemon on; on loopback also its `localhost`, `127.0.0.1`, `[::1]` spellings) and `--allow-origin`; a request without `Origin` (not a browser) is accepted; `Host` is ignored (DNS rebinding). A daemon bound to `0.0.0.0` so serves its own page through any of the machine's addresses; a host name or a forwarded port needs `--allow-origin` |
| Unix socket mode 0600 | bound inside a new 0700 directory, set to 0600, then hard-linked into place (fails instead of replacing a socket another daemon bound meanwhile), so it is never reachable with a wider mode; removed at exit only if it is still the same file |
| default socket `$XDG_RUNTIME_DIR/kiseki.sock` | the same, and no fallback: without `XDG_RUNTIME_DIR` the daemon and the CLI ask for the path (a fixed name in `/tmp` could be taken by another user) |
| bounds (section 1: outbound 1 MiB) | also: 64 connections at once over both listeners (one more: on TCP `503`, no thread, the request head read for at most 100 ms in all; on the Unix socket the accept thread sends the hello and reads one request of at most 4 KiB that must be complete within 250 ms of the accept, a total deadline rather than a per-read timeout, so a client trickling bytes holds the accept thread at most that long: an `estop` is honoured and answered, anything else answered `busy`, then closed, so idle connections never keep a new client from stopping the printer, DECIDED 2026-11-30); requests over 1 MiB end the connection, on the WebSocket at the frame header (`tungstenite` frame and message limits), before the payload is buffered; 256 requests of one client waiting for the intake (one more: `busy`; an `estop` is always taken). No idle timeout: a subscriber is idle by nature. A failed `accept` (out of descriptors, a connection aborted before it was taken) never ends a listener: it is logged once per kind, the acceptor pauses 20 ms and goes on |
| a Unix client that closes its sending side | still gets its answers (`echo request \| nc -U socket`): the connection is closed once every request it sent is answered, or at the first failed write |
| the monitor page takes the monitor's address from a setting | not built: each page talks to the server that served it (`#/control` from `kiseki-daemon`, `#/monitor` from `kiseki-monitor --web`); one front door is slice 4 (ksk-htax) |
| `--data` default, `<data>/gcode/` | as proposed; the directory is created at start |
| data directory journal | nothing on disk (as proposed for slice 1) |

**The open assumption of section 1** (a thread outside a virtual world
waking a participant): checked by reading `kiseki-time` and by
`crates/kiseki-daemon/tests/outside_wake.rs`. The wake-up is delivered,
but at whatever virtual instant the world has reached (not
deterministic), and one landing between a waiter's registration and its
hand-over of the run token leaves a stale deadline event and the world's
count of timed waits one too high until it fires, which weakens the stall
detector (bean ksk-t6c7). The daemon therefore does not do it: a server
thread only pushes, `DaemonHandle::submit*` notifies only when the caller
may block on the clock, and the intake polls every 10 ms.

**`estop` path, measured on the simulator** (ideal in-memory links,
in-process clients, virtual time from the request to the answer, i.e.
`Machine::halt` has returned and every device acknowledged its halt).
The tests send the stop without waiting and sample the simulator every
250 us until the answer, asserting (a) the answer within the 100 ms
target, (b) toolhead travel meanwhile no more than 200 mm/s (the
example's top speed) times the wait, (c) no driver energised and no
heater switched on after the request except by a request already in
flight (seen within 1 ms), and that nothing steps after the answer:

| the stop arrives during | instants | worst | test |
|---|---|---|---|
| `machine.enable` (from released) | 6, 0 to 120 ms | 21.3 ms (the settle's 20 ms step) | `estop_through_every_operation_kind_is_prompt` |
| `machine.home` | 9, 0 to 1.5 s | 2.3 ms | the same |
| a long `G1` | 9 | 2.5 ms | the same |
| a heat wait (`M109`) | 9 | 0.5 ms | the same |
| `BED_MESH_CALIBRATE` | 9 | 2.5 ms | the same |
| `machine.recover` | 6, 0 to 120 ms | 11.3 ms | the same |
| a job of six `G28 X`, across the end of the second line | 19, 1 ms apart | 2.3 ms | `estop_across_job_line_boundaries_is_prompt` (was 7.2 s) |
| a job `G28` / `BED_MESH_CALIBRATE`, across the end of the homing | 7 | under 100 ms | `estop_between_homing_and_bed_mesh_is_prompt` (was 27.7 s) |

In `kiseki-machine` itself (`crates/kiseki-machine/tests/integration/halt.rs`): a
halt across the boundary of back-to-back homings, 20 instants, worst
3.0 ms; at 24 instants of a recover, each under 30 ms (asserted); the
review's sweep of 1362 instants through a recover, rerun on this code:
worst 17.5 ms (was 129.5 ms). With the device not answering during a
recover: 695 ms (the 500 ms timeout of the request in flight, then the
halt's own 200 ms wait for the mute device): inside the 1 s bar, over the
100 ms target, and bounded by the request timeout. A request arriving on
a socket adds the intake poll (10 ms at most in a virtual world; none on
a real clock). This says nothing about hardware: the link write times
and device round trips are not measured there (OPEN, slice 2).

**Shutdown** (`Daemon::shutdown`, also on drop): first no further command
starts; then the running one is cancelled (a job) or aborted (anything
else), repeated every 20 ms until the command thread has left it, so a
`job.start` caught between being taken and its job existing is not
missed; a command taken from the queue after the shutdown began is
answered `cancelled`. Bounded (DECIDED 2026-11-30, user): if the command has not ended
after 1 s of that (a job
whose homing would finish first), the machine is halted
(`Machine::halt("daemon shutting down")`), which ends it; after 5 s the
daemon stops repeating and goes on closing (it still joins the command
thread, so a command that ignored the halt too would hold it). Shutdown during `G4 S30` takes 1.0 s
(`shutdown_during_a_console_dwell_is_bounded`; was 29.3 s), during a
job's start under 1.5 s (`shutdown_during_a_job_start_ends_promptly`;
was 10.8 s when it landed in the job's homing). `Drop for Daemon` is the
same path.

**Changes outside the daemon crates**: `kiseki-time`: `Lock::lock_urgent`
(additive; `lock` and `try_lock` hold back while an urgent caller
waits). `kiseki-machine`: `Machine::try_status`,
`Machine::set_recover_gate` with `MachineError::RecoverRefused`,
`Machine::enable` starting an operation and ending on the abort flag
(before each driver and during the settle wait), and the halt-pending
rule (`HaltGate`, `Machine::halt_pending`): `begin_op` is fallible,
every clear of the abort flag goes through `clear_abort`, `recover`
checks for a pending halt, a fault while a halt is pending carries the
halt's reason. These change behaviour without a daemon only in that a
halt is now prompt (`ks`'s signal halt included).
`kiseki-httpd`: `Limit`, `serve_limited` (later removed: no caller
passed a limit; the daemon bounds its own listeners with `Limit`), a
message cap argument to `accept_websocket` (the monitor passes 64 KiB).

**Known and left** (slice 2, ksk-dbvq): `files.list` reads the directory
on the intake thread, in front of whatever follows it there, an `estop`
included (a local directory; a slow mount would delay it); the
loopback TCP port is open to every local user (decision 8;
`--no-listen` leaves the owner-only socket); bring-up still reports and
clears faults latched on the devices (`Machine::start`), which with real
devices needs a line under decision 6; server threads are not joined
(they end with the process); no automated test for signals or for
`ks --daemon` against a daemon.

**Tests.** `crates/kiseki-daemon/tests/daemon.rs` (virtual time, through
`LocalClient`): bring-up to idle; a config that does not load; console
G-code and typed calls; a print start to finish with progress; pause,
resume and console refused while printing and while paused; cancel; estop
mid-move with the bound, during a print, while paused and during
bring-up; a device fault during a print with no automatic recovery; two
clients with one subscribed; malformed and unknown messages; a client
disconnecting mid-request; the queue bound; the same seed giving the same
event log. The latch: a stop behind a queued recover, enable, home and
move (the review's reproduction); stop and recover in one instant in
both orders; a stop at 18 instants from 0 to 500 ms after a recover
request; a stop with six commands queued (a `job.start` among them); a
job file of `M999` lines against the recover gate; two stops; stop,
recover, normal operation. The bound during enable, homing and a heat
wait. The document advancing during homing and a move. Job control
orderings; a shutdown at five instants of a `job.start` and a daemon
dropped without `shutdown`; the per-client inbox bound with an `estop`
behind it. `tests/server.rs` (real sockets): Unix socket framing, mode,
typed errors and a vanished client; the WebSocket Origin check, also on
a wildcard bind; an oversized WebSocket frame cut at its header; the
connection bound on both listeners; a half-closing Unix client; a socket
client driving a daemon in virtual time. `tests/outside_wake.rs`: the
assumption above. `kiseki-api`: parsing, round trips, the fixture
(`web/src/lib/api/fixture.json`: field names and leaf types checked by
`npm run check`, enum values by `npm test`, `schema.test.ts`, against the
fixture's `enums` lists, which a Rust `match` without a wildcard keeps
complete).

## 13. Slice 2 as built (2026-12-01, ksk-dbvq)

Simulator and pty only; nothing has run against the SKR (hardware tests
#196 to #201). User guide: [user/06-running-kiseki.md](user/06-running-kiseki.md).

**What it adds.**

| piece | where | what |
|---|---|---|
| real link source | `kiseki_daemon::real_source` | every bring-up calls `kiseki_machine::open_links_with` (serial path, USB id under `/dev/serial/by-id`, CAN discovery on Linux); dropping the links closes them |
| the binary without `--sim` | `src/main.rs` | the config's devices on the real clock; `--no-rt`; `--sim-pace`/`--sim-realtime` only with `--sim`; the simulator's eddy-probe-calibration override only with `--sim` |
| bring-up retry | `CommandThread::run` | while there is no session (`no-device`) and the config loaded, a bring-up every 2 s (`BRING_UP_RETRY`, decision 6), and at once on a queued `session.reconnect`; the summary stays `no-device` during a retry and a failure is logged only when its reason changed |
| `session.reconnect` | `kiseki-api` (queued), `CommandThread::reconnect` | ends the session (`Machine::shutdown`: heaters off, every device halted, motors released), starts a fresh console interpreter, brings up again; answer `{output, machine}`, or `io` with the bring-up error (the daemon is then in `no-device` and retries by itself). Allowed in `no-device`, `idle`, `faulted`, `shutdown` (section 3's table); refused while `connecting`, printing or paused |
| device presence | state document | `machine.devices[].link_failed` (slice 1's field) now matters: a lost link faults the machine ("device `main`: link: Disconnected") and names the device; `ks --daemon status` prints one line per device |
| telemetry tap across sessions | `Tap::detach` in `kiseki-machine/src/telemetry.rs` | the tap's listening sockets survive a session change; its clients are closed and a new connection gets the new machine's `hello` |
| longest machine-lock hold | `kiseki_time::Lock::longest_hold`, `Machine::longest_lock_hold` | per lock the longest hold and the source location that took it; published as `machine.lock_hold_max_s` |
| real-time priority | `main.rs`, bring-up | as `ks`: requested for the link threads unless the config says `realtime-priority #false` or `--no-rt`; a refusal is one warning event per thread |
| a failed daemon thread | `FatalGuard` (core.rs), the panic hook in `main.rs` | every thread of the core (command, intake, publisher) and of the server (Unix acceptor, connection reader and writer, HTTP/WebSocket connection) holds a guard as its first local: if it unwinds, `Shared::fatal` latches the stop (and keeps it in the latch file), halts the machine (heaters off, every device halted), closes the queue and calls `DaemonOptions::on_fatal`. In `kiseki-daemon` that hook, and a process-wide panic hook for every other thread (link threads, the signal thread, `kiseki-httpd`'s acceptor; it only records the thread's name, since the panicking thread may hold any lock), are seen by the main loop within 100 ms; it runs the same halt (once: when a guard's halt has already begun, `DaemonHandle::fatal` returns only once that halt has finished, `halt_done`) and exits with code 70 (PROPOSED), at the latest 3 s after the panic (the hook starts a timer that exits regardless of the halt; this also bounds a panic during a shutdown, after which the process exits 70 as well). The hook records lock-free (`FailedThread`: an atomic flag and the first name), so it can neither block nor lose a panic. A second panic inside the guard's halt while the thread unwinds aborts the process: the links close with it (a USB board turns its heaters off at once, a CAN board at its host-loss timeout). In the library with no `on_fatal`, a failed intake thread leaves later requests unanswered (only tests run so). A supervisor then restarts the daemon, which comes up latched; failing that, the links are closed with the process and the boards' host-loss timeout is the backstop. No `panic = "abort"` profile: tests would lose their unwinding |
| latch across restarts | `DaemonOptions::latch_file` (`estop-latched` in the data directory) | written by every `estop`, a failed thread and a fault held at bring-up; removed by the `machine.recover` that clears the latch; present at start: the daemon comes up latched (the new machine halted, `faulted` with the reason, an error event) |
| faults the boards held at bring-up | `CommandThread::bring_up`, `bring_up_fault_is_benign` | `Machine::start` still clears them on the device (the CLI's rule, unchanged); the daemon reports a `HostLost` alone as a warning and latches on any other kind (a halt, a heater or sensor fault, a stall, a keepalive loss) as an emergency stop: the machine is halted with the fault as its reason and only `machine.recover` clears it (PROPOSED, question for the user) |
| clients | `ks --daemon reconnect`, web `#/control` "Reconnect" | |
| systemd | [user/examples/kiseki.service](user/examples/kiseki.service) | a user unit example; not run |

**The emergency stop with devices that come and go.** The latch of
section 12 is unchanged and also spans sessions: a `session.reconnect` is
taken while the latch is set (it is the only way back after a stop on a
lost link, which no recover can clear), the new machine is halted as it
comes up (bring-up checks the latch under the lock that publishes the
machine), and only a `machine.recover` requested after the stop clears
it. A retry in `no-device` does the same. An `estop` with no machine (in
`no-device`, during bring-up, while a reconnect's session ends or in the
gap before its bring-up) latches, is logged as an event and is answered
`halted: false, pending: true`: the next machine is halted as it comes
up; a machine being shut down has had its heaters turned off and its
devices halted first.

**The latch across a restart.** The latch is also kept in a file
(`DaemonOptions::latch_file`; `kiseki-daemon`: `estop-latched` in the
data directory), so a restart (by hand or by the systemd unit's
`Restart=on-failure`) is never an unrequested recover: the new process
comes up latched, its machine halted, `faulted` with the reason, and only
`machine.recover` clears it (and removes the file). Faults a board held
from before the session are read the same way: `HostLost` alone (what
every end of a previous host leaves behind: its link closed or its
timeout ran out) is a warning and the daemon comes up `idle`; every other
kind latches (DECIDED 2026-12-01, user). The daemon looks at the board's
latched fault and at every further fault record that reaches it during
the bring-up (`ClearedFault::latched` false), and latches and writes the
file as each is cleared on its board (`Machine::start_with`), before the
rest of the bring-up. Residual: the board keeps only its first fault; a
record it published while no host was connected (or before the host's
identify drain) is lost, so a serious fault raised after a `HostLost`
latch in that time is not seen (bean ksk-fnt6: a device-side report of
every serious fault since boot). The board itself turned its heaters off
for both faults.

The latch file's failure paths: a file that exists but cannot be read
(no permission, an I/O error, a directory at the path) starts the daemon
latched, the error in the reason and in `last_error`; a write that fails
(at an `estop`, a failed thread, a bring-up fault) is an error event and
stays in `last_error`, the in-memory latch and the halt are unaffected;
a remove that fails at `machine.recover` is reported in the recover's
output and in `last_error` (the recover itself succeeds; the next start
comes up latched again until the file can be removed). `--sim` keeps its
own file (`estop-latched-sim`), so a simulated stop or recover never
touches the real printer's.

Crash windows (milliseconds): an `estop` halts first and writes the file
after (a write can stall on slow storage; the halt must not wait for it),
so a crash between the two leaves neither the file nor a board fault (a
host halt latches none on the device) and the next start is idle. At
bring-up the file is written right after each fault is cleared on its
board; a crash between the clear and the write loses that fault (closing
it needs a fault report readable without clearing, bean ksk-fnt6).

Bring-up identifies every board first (pass 1) and clears faults only in
pass 2. So a serious fault held by one board is cleared, reported and
latched only after **all** boards pass identification: while another
board is refused, the daemon shows `no-device` with the refusal text and
not that fault, which stays on the board (nothing is energised; it is
read on the first bring-up that passes pass 1). Power-cycling that board
meanwhile loses the record (ksk-ozdo; test
`a_refused_later_device_leaves_an_ordinary_fault_uncleared`).

**Safety argument for the new paths** (hazard -> mechanism -> bound):

| hazard | mechanism | bound |
|---|---|---|
| a device lost mid-print keeps heating or moving | device side, unchanged: the host-loss timeout (default 5 s) releases the drivers and device-side thermal safety turns heaters off; USB disconnect stops the link. Host side: the machine's service pass sees the failed link and faults (heaters off on every reachable device, the job ends `failed`) | host fault 20 ms of virtual time after the far end closed (simulator); device side as the device's timeout |
| the daemon re-energises a printer by itself | decision 6: no reconnect after a fault; the retry runs only with no session; every bring-up leaves motors released and heaters off; a latched stop halts the new machine | none: nothing energises without a command |
| a reconnect drops Z | it is explicit (`session.reconnect`) and says "motors released" in its answer, as decision 6 requires | |
| the daemon's own failure leaves heaters on | a panic in any thread: `FatalGuard` or the panic hook halt the machine and the process exits 70 (above); process death (crash, SIGKILL, an abort on a second panic during the guard's halt): the devices' host-loss timeout (USB: heaters off at the link close; CAN: at the timeout) and thermal safety; SIGINT/SIGTERM: job cancelled, then `Machine::shutdown` | a failed core thread: halted and the exit hook called within 5 ms of virtual time (`tests/fatal.rs`, intake and command; the publisher within its 250 ms period); in the binary plus at most 100 ms to the exit, which comes at the latest 3 s after; device timeout (5 s default); shutdown as section 12 (halt after 1 s, close after 5 s) |
| a board not adopted at bring-up keeps a dead host's drivers enabled (and heaters commanded) while the daemon retries every 2 s (ksk-qung) | two mechanisms. (1) A board refused in pass 1 (id, previous id, schema or build hash, link kind) gets identify and describe only, which do not restart its host-loss timer (device side). (2) A bring-up that fails after pass 1 (a later board locked out, a missing resource, a driver mismatch or setup error, a thermal error) makes every board it had started safe before it returns: halt, heaters off, every motor released, 200 ms per request, a mute board skipped; the config's host-loss timeout is set only after the whole bring-up passed, so a failed bring-up never gives a board a longer timeout than it had (it never sets `Off`; a board whose dead host had set `Off` keeps it). The same code serves the retry, `session.reconnect`, `config.reload` and `ks --config`; a panic on the command thread unwinds through the cleanup. Backstop: each board's own timeout, unchanged by the failed bring-up. Residuals: a dead host's `Off` survives a failed bring-up (the cleanup never sets a timeout, so a board it cannot reach, because it did not answer the halt, then has no backstop at all and keeps its drivers until power-off); another daemon thread panicking (exit 70) or the process being killed in the middle of a bring-up leaves only the device timeout; and a second process on the same board, now refused before it sends anything by the device ownership lock ("Device ownership" below, ksk-67fo), except a host on another machine on the same CAN bus or a program that ignores the lock. Heater commands lapse at their deadline whatever happens | (1) released at the timeout in force from the dead host's last message (5 s default), heaters off at the command deadline (2 s): 5.00 s and 2.0 s on the simulator, refusing retry every 2 s for 60 s (`kiseki-host/tests/refused_board.rs`). (2) released and heater off by the end of the first failed attempt: 0.18 s after the host died through the daemon, 0.20 to 0.31 s at machine level, never re-enabled over 60 s of retries (`kiseki-daemon/tests/failed_bringup.rs`, `kiseki-machine/tests/integration/failed_bringup.rs`); the next accepted bring-up reports `HostLost` from a previous session only if the timeout ran out first, which does not latch |
| a tool reading a board (a debug `ks`, a monitor) keeps a dead host's drivers enabled by polling it (ksk-ah7s) | the host liveness table (device side, protocol.md "Host liveness"): reads never restart the host-loss timer (identify, describe, the plain clock exchange, position, inputs, status, statistics; the read forms of `driver/reg` and `host/timeout`); the daemon's session keeps its devices alive with `kiseki/host/alive`, sent wherever it sent the clock exchange (every 100 ms idle per device, 250 ms in long waits; at most 250 ms by rule, a quarter of the 1 s minimum timeout). Residual: a tool sending commands (enable, halt, fault clear, LED writes) to a board is its host and keeps it alive | released at 5.00 s, heater off at 2.0 s, with every read polled at 10 Hz for 60 s (`kiseki-host/tests/refused_board.rs`); an idle session at a 1 s timeout held 10 minutes on USB, CAN and a probe-only RP2040 (`kiseki-machine/tests/integration/liveness.rs`); a 12 s pause and a 12 s `G4` in a print held at 1 s (`kiseki-gcode/tests/integration/job.rs`) |
| a restart clears a stop or a board fault | the latch file; faults held at bring-up other than `HostLost` latch | none: the latch holds until `machine.recover` |
| an estop waits behind a lost device | a write to a closed link fails at once; the halt's own device wait is 200 ms per mute device | 0.0 ms of virtual time with the only link closed (simulator) |
| the estop waits for the machine lock | section 12's rule; the longest hold is now counted per session (`lock_hold_max_s`) | the hold itself can be long (a homing approach holds the lock for its whole approach: 11 s in the test), but a halt does not wait for it: the abort flag ends the holder first (section 12's table) |
| shutdown hangs on a gone device | `Machine::shutdown` tries every device with its request timeout | 11 ms of virtual time with the link lost (simulator) |
| shutdown during a reconnect | the poll loop of section 12 has no machine to halt while the session ends or the new one comes up; a reconnect that sees the shutdown after its session end does not bring up again | the session end (`Machine::shutdown`, as the row above) plus, if the shutdown arrived after the reconnect's own check, one `Machine::start`: per device the link open, identify, clock sync and driver setup, each bounded by its request timeout (seconds with a silent device; not measured). Nothing is energised by a bring-up, and the latch and the shutdown apply as soon as it returns |

**Measured** (virtual time unless said; simulator links behind the same
daemon code as real devices; `tests/devices.rs`, `tests/real_device.rs`):

| case | result |
|---|---|
| `estop` mid-move after a reconnect, 3 instants | worst 0.4 ms (request to every device's halt acknowledged) |
| `estop` with the only link lost | 0.0 ms |
| far end closed to machine faulted | 20 ms |
| absent device plugged in to `idle` | under 2.5 s (the 2 s retry) |
| shutdown with no device / with the link lost | under 100 ms / 11 ms |
| `estop` through the real binary, `SerialLink` over a pty (real time, the test machine) | about 1 ms |
| longest lock hold in a session with homing | 11.0 s (homing approach; see above) |

Hardware numbers are owed (#198).

**Differences from sections 1 to 9** (PROPOSED rows in
[decisions.md](decisions.md) unless `impl`):

| proposal | built |
|---|---|
| slice 2 includes `config.reload` and `SIGHUP`, and section 3 lists `machine.abort`, `queue.clear`, `log.get` | none of the four is built in slice 2: deferred to bean ksk-2j7t (the brief for this slice excluded them although this proposal lists them for slice 2); built since as a separate small slice (section 14) |
| SIGINT/SIGTERM follow the CLI rule (halt, motors kept enabled) | the daemon shuts the machine down (heaters off, every device halted, **motors released**), after cancelling a running job; the CLI's rule keeps them enabled only because the CLI exits without dropping its machine (whose drop releases them). Question for the user |
| `session.reconnect` while an estop is latched: not specified | taken; the new machine is halted as it comes up; the latch stays until a recover requested after the stop |
| bring-up retry: every 2 s | as proposed; the summary stays `no-device` during a retry (not `connecting`), and a repeated failure with the same reason is not logged again |
| a reconnect keeps the console's state | the console starts with a fresh `Interpreter` (G90, feed and E belong to the old machine) |
| real-time priority | as the CLI; the systemd example raises `LimitRTPRIO` |

**Known and left** (bean ksk-2j7t): `files.list` still reads the
directory on the intake thread; `Machine::start` still reports and clears
faults latched on the devices at bring-up on the device side (the daemon
latches on every kind but `HostLost`, above); server threads are not joined; CAN devices go
through the same source but no test covers them (no SocketCAN in the
tests); the pty test shares the load sensitivity of ksk-74xx.

**Tests.** `crates/kiseki-daemon/tests/devices.rs` (virtual time; a link
source that behaves as an absent, present or unplugged device over the
simulated printer): absent at start, one error event over ten retries,
`idle` within 2.5 s of the device appearing; a device lost mid-job
(faulted, link named, job failed, heaters off, a prompt `estop`, no
automatic recovery, recover refused, reconnect with the device absent
answered `io` then `no-device`, the retry bringing it back halted under
the latch, recover, a move); reconnect from idle (motors released, homing
lost, fresh console, the tap's socket serving the new machine, the lock
hold reported); reconnect refused while printing; `estop` mid-move on a
reconnected session at three instants; shutdown with no device and with a
lost link. `crates/kiseki-daemon/tests/real_device.rs` (real time, a real
`kiseki-daemon` process without `--sim`, the device on a pty through a
symbolic link): `no-device` while the link is missing, bring-up by the
retry, enable, home, a move checked on the simulated toolhead, an `estop`
during a long move with a heater on (halted, targets 0, no motion
afterwards), recover, the pty closed (faulted, `link_failed` set, still
faulted 3 s later), a new device on the same path and `session.reconnect`,
SIGTERM (exit 0, socket removed, heaters off on the device).
`kiseki-time`: `a_lock_records_its_longest_hold_and_where`.
`crates/kiseki-daemon/tests/fatal.rs` (virtual time; the review's
findings): a panic injected (`DaemonHandle::inject_panic`) in the intake,
the command and the publisher thread with a heater on (and a move running
for the first and last): heater off and staying off, no motion, the exit
hook called once, the latch file written; a restart after an `estop`
comes up `faulted` and latched until `machine.recover`, then `idle`; a
board holding `OverTemp` at bring-up latches (shown in the reason and an
error event) and stays latched across a further restart; a board holding
`HostLost` comes up `idle` with a warning; an `estop` while a reconnect
has no machine is logged and answered `pending`. Delta review fixes: the
exit path called while a guard's halt runs returns only after it
(`the_exit_path_waits_for_a_guarded_threads_halt`), the same for a panic
in an unguarded thread recorded by the hook (`tests/panic_hook.rs`), an
`OverTemp` record behind a `HostLost` latch latches, an unreadable latch
file starts latched, a failed write at an `estop` still halts and is
reported, a failed remove is reported by the recover.

### Device ownership (ksk-67fo, 2026-12-01; simulator and pty only)

| hazard | mechanism | bound |
|---|---|---|
| a second host process (another daemon, `ks --config`, the plain `ks`, `ks devices`, `bootloader`) talks to a board a running print owns: its bring-up (failed: `make_safe` halts and releases every motor; succeeded: configure releases the configured steppers) kills the print and drops an unbraked Z; two readers on one tty steal each other's bytes | every host open of a device goes through a lock first (`kiseki_link::owner`): an exclusive non-blocking `flock` on a lock file per device in one lock directory. `SerialLink::open` and `SocketCanIo::open` take it themselves, so no host open site can skip it (a simulated device, `SocketCanIo::open_device`, takes none); `open_links_with` claims every device of the config (sorted, all or nothing) before touching any. Opening a serial node by any path also claims the USB identity of the board behind it (sysfs and by-id, nothing sent), so an identity owner is never bypassed by a path. The daemon's link source and an interactive `ks --config` session keep the identity locks of their last successful claim for their life (through `no-device` retries, faults, `session.reconnect`, `config.reload`), not per port open | the second process is refused before it opens the device: not one byte, not an Identify (asserted on a pty's master side, `kiseki-daemon/tests/ownership.rs`). The kernel drops the lock with the owner's last descriptor (exit, crash, `kill -9`): no stale lock exists to recover |

What is locked (lock files in the lock directory, "Lock directory" below):

* `dev-<major>-<minor>.lock`: the serial node a path resolves to (symbolic
  links followed), so `/dev/ttyACM0`, its `/dev/serial/by-id` name and a
  `path=` symlink contend. The node lock of a USB board is held only while
  its port is open (the link holds it): when the port closes or the board
  disappears it goes, so another board that later gets the same
  `ttyACM*` number is not blocked by a stale owner. A node with no USB
  identity (a pty, a non-USB tty: its number cannot pass to another board)
  stays locked by a long-lived owner.
* `usb-<id>.lock`: a USB device by identity. A `link id=` device's id (and
  its `previous-id`) is held even while the device is absent. And every
  opener of a serial node by any path (`SerialLink::open`, so the plain
  CLI, `devices`, `bootloader`, a `path=` config) also claims the identity
  of the board behind that node, all or nothing with the node lock. The
  identity is found without talking to the device
  (`kiseki_link::owner::usb_ids_of_node`): from sysfs, the kernel's own
  record (`/sys/dev/char/<major>:<minor>` up to the USB interface's
  `bInterfaceNumber` and the device's `manufacturer`, `product` and
  `serial`, formed into udev's by-id name), present as soon as the node
  is, with or without udev; and from the `/dev/serial/by-id` links that
  resolve to the same node (udev's record, a few milliseconds later). Both
  map to an id by the one function the by-id lookup uses (`usb_id_of`). A
  pty, a non-USB tty or a board that is not a Kiseki device (a bootloader)
  has none. So a board another process owns by id is refused under every
  name, also while its owner has no port open: absent, back under another
  `ttyACM*`, between two `no-device` retries; the owner keeps the
  identity across a reset or a reflash that renames it, so the board is
  refused again as soon as it comes back as a Kiseki device. While the
  board is in its bootloader it has no Kiseki identity: only the node
  lock applies there (held only while some process has that port open),
  so any opener reaches it. The flash tool
  must therefore hold the
  identity lock itself for the whole flash and match the bootloader by
  USB port, not by name; the primitive is there: one owner may hold the
  old and the new id at once, with no port open
  (`kiseki_link::owner::claim_all`, `Claim::UsbId`, `Claim::CanDevice`).
  Two boards with the same USB serial (Kiseki ids come from the chip's
  unique id, so only a misbuilt or cloned image) share one identity lock:
  the second is refused while the first is owned. The sysfs walk takes
  the first ancestor of the interface that is a USB device (`idVendor`);
  one without a `serial` has no identity (never its hub's).
  Locks are taken identity first, then nodes (each group by name): a
  process refused on a board's identity never holds that board's node
  lock, even for a moment, against its owner's retry.
  The open is checked against the claim: `SerialLink::open`
  (`kiseki_link::owner::claim_and_open`) stats the open descriptor and
  requires the node it locked, with USB ids recomputed from that node
  among those it claimed; a board unplugged and another one on the same
  name between the claim and the open is closed again without a byte
  written, the locks released and the whole claim and open retried
  (three times, then refused: "changed while it was being opened").
* `can-<iface>.lock` and `can-<iface>-id-<id>.lock`: a CAN interface as a
  whole (discovery resets every node's id, so two hosts on one interface
  cannot coexist; two printers on one bus need one daemon) and each CAN
  device by identity.

Choices (PROPOSED, `docs/decisions.md`): the directory (`/run/lock` is a
world-writable sticky tmpfs on Debian-family systems and is not aged by
cleaners); an unusable directory is a
refusal, not a fallback (two processes falling back to different places
would not contend); a second daemon on an owned device does not refuse to
start: it stays in `no-device` with the ownership error in `last_error`
and takes the device when the owner exits; the plain CLI is refused with
no override flag (a second reader on a tty cannot work anyway; inspect a
daemon-owned printer through the daemon). The error a second process
sees:

```text
device `main`: cannot open /dev/serial/by-id/usb-Kiseki_..-if00: /dev/serial/by-id/usb-Kiseki_..-if00 is in use by another Kiseki process (pid 1234, kiseki-daemon); stop that process (or send the command to the daemon that owns the printer) and try again
```

Lock directory and files, threat model (PROPOSED): local users of a
shared machine. Kiseki must never damage a file through the lock
directory; denial of service stays possible. The directory must be a real
directory (checked with `lstat` on every claim, never trusted because it
exists), owned by root or the current user, and sticky if group- or
world-writable (any other writer could remove a held lock file);
anything else is refused with the reason. A missing directory is created,
then checked (so a race with another process creating it is decided by the
check, not by who was first), mode `0755`. A lock file is opened with
`O_NOFOLLOW | O_NOCTTY | O_CLOEXEC` (never through a symbolic link, never
truncated through one), must be a regular file with one link (`fstat`),
and the owner text is written only after the lock is held and the path
was checked to still name the locked inode (a file removed or replaced
between open and lock is retried, four times, then refused). What stays
possible for another local user: holding or pre-creating lock files
(every Kiseki process is then refused for that device), and with write access to the directory, removing a lock file while it is
held (only its owner or root can in a sticky directory: a second process
then locks a new file of the same name; nothing in Kiseki removes one).
A user who pre-creates a lock file is its owner: when a victim's process
later locks that file, the pre-creator can still unlink it (even in a
sticky directory) and so split ownership at will; preventing it would
need a file-owner rule that breaks sharing one directory between users,
so it is a documented residual of the local-user model. Only the last
component of the lock directory path is checked: every directory above
`KISEKI_LOCK_DIR` must be writable only by root or the user (the default
`/run/lock` is root's and sticky); lock files are opened by path, not
relative to a checked directory descriptor (std has no `openat`; the
parent's permissions are what stop a swap).
The owner text (`pid N, program`) is a hint as recorded by the holder.

#### Lock directory

Resolution by user (`kiseki_link::owner::resolve_lock_dir`; user
decisions 2026-12-02, ksk-8ezm; the uid and both base paths are
parameters for the tests):

1. `$KISEKI_LOCK_DIR` if set (not empty): used as it is, for every user;
   if it is unusable every claim is refused (never replaced).
2. Root (effective uid 0): `/run/lock/kiseki`, created `0755` if missing,
   the directory rule above; unusable = refusal.
3. Any other user: `$XDG_RUNTIME_DIR/kiseki`. `$XDG_RUNTIME_DIR` must be
   absolute and a real directory owned by this user; `kiseki` is created
   `0700` if missing and must pass the directory rule. Unusable, or
   `XDG_RUNTIME_DIR` unset, = every claim refused with the reason and
   `KISEKI_LOCK_DIR` named as the way out. Such a process never looks at
   or creates `/run/lock/kiseki`.

One process always resolves one directory: there is no fallback between
directories, so one user never has two owners of a board. The per-user
directory is checked again at each claim (a directory that became unsafe
after the resolution is refused, not used). Not covered, accepted (user,
2026-12-02: printers are not shared between users): a root process and a
non-root process, or two different users, do not see each other's locks.
The same holds for one user through `sudo`: by default it drops
`XDG_RUNTIME_DIR` and `KISEKI_LOCK_DIR`, so the program runs as root on
`/run/lock/kiseki`; with `sudo -E` root uses the kept `KISEKI_LOCK_DIR`
and, if that directory does not exist yet, creates it owned by root, so
the user's own claims there are refused (the refusal names the
directory) until it is removed.
A daemon run as a systemd user unit has the user manager's
`$XDG_RUNTIME_DIR` (`/run/user/<uid>`, also with lingering), the same as
that user's login shells, so its CLI sees its locks. A daemon run as a
system service under a non-root `User=` has no `XDG_RUNTIME_DIR` unless
the unit sets one: give it `RuntimeDirectory=` and
`Environment=KISEKI_LOCK_DIR=/run/<name>`, and the same
`KISEKI_LOCK_DIR` to every CLI meant to contend with it.

Inside one process the locks are shared (a counted handle; the lock goes
with the last one). The lock descriptor is close-on-exec: a child process
(`ks machine` runs `stty` to set the terminal) never holds a lock
(tested). On top, serialport opens every tty
with `TIOCEXCL` (a second open gets `EBUSY` while the port is open,
except for root): defence while a port is open, not between retries.

`make_safe` (release every motor on a failed bring-up) is unchanged: it
now only reaches boards this process owns, which is what it was written
for; narrowing it would leave a dead host's motors on boards the config
does not name enabled.

Only hosts lock. A simulated device (`ks-sim --can`, which opens the
interface with `SocketCanIo::open_device`, and the device end of a
simulator pty) takes no lock, so simulated devices and one host share a
`vcan` interface (`kiseki-host/tests/vcan_sim_process.rs`, two
processes). A host that opens a simulator's pty (`ks --sim
--pty`, the tests) locks it like any tty, in the lock directory in effect;
plain `--sim` (in memory) takes no lock. Tests never use the system
directory: each test process sets its own
(`kiseki_link::owner::private_lock_dir_for_tests`) and passes it to the
binaries it starts.

Residuals: a host on another machine on the same CAN bus (the lock is
per machine); a program that ignores the lock (an old binary, another
firmware's host, `cat /dev/ttyACM0`; root also bypasses `TIOCEXCL`);
processes that see different `KISEKI_LOCK_DIR` values or run as
different users (above); the local denial
of service above; a board whose identity cannot be read when it is opened
by path (sysfs not mounted and no by-id link: a container) is locked by
its node only; a board in its bootloader (not a Kiseki USB name) has no
identity, so the flash tool must hold the identity itself. The node of a USB board no
longer outlives its port, so a `ttyACM*` number another board gets after
an unplug is never blocked (review finding 6). Hardware test 227.

## 14. Slice 2b as built (2026-12-01, ksk-2j7t)

The four methods slice 2 left out, on the simulator only; nothing has run
against the SKR (hardware tests #220 and #221). User guide:
[user/06-running-kiseki.md](user/06-running-kiseki.md), "Reloading the config" and
"Abort, cancel, estop". No wire or `kiseki-machine` change; `kiseki-api`
gains the four methods and their results (fixture and `web/` types
updated).

| method | class | answer | what it does |
|---|---|---|---|
| `config.reload` | queued (also `SIGHUP`) | `{outcome, errors, output, machine}`, `outcome` one of `unchanged`, `invalid`, `reloaded` | section 6: the file is loaded again (`DaemonOptions::reload`, a `ConfigLoader`; `kiseki-daemon` uses the start-up loader: same file, board directories and `--sim` adjustments). Invalid: `errors` holds the diagnostics, nothing changes (with no config loaded yet the state's diagnostics are replaced). Equal to the running config (`same_config`: `Debug` without warnings and without the board files' `origins` positions, cut out with a scanner that knows the string literals; text that cannot be cut cleanly counts as changed): nothing happens. Changed: the session ends as for `session.reconnect` (`Machine::shutdown`: heaters off, every device halted, motors released; the telemetry tap keeps its sockets), the new config is taken (state `config` updated, `config-error` left), a fresh console interpreter, and a bring-up; a failed bring-up is `reloaded` with `machine: null` and the 2 s retry continues with the new config. Allowed in `config-error`, `no-device`, `idle`, `faulted`, `shutdown` (section 3's table), and while an estop is latched |
| `machine.abort` | immediate | `{running, effect}`: the queued method that was running (`null`: none) and `effect`: `nothing`, `signalled` (passed on; it ends at its next check; an idle dwell is now ended, user decision 2026-12-03) or `not-abortable` (`config.reload`, `session.reconnect`, `machine.recover`: nothing was done, no mark set, no `Machine::abort`) | `Machine::abort` on the running console or typed command (see below). Refused while `printing` or `paused`. `estop` is the reliable stop |
| `queue.clear` | immediate | `{dropped}` | every queued command not yet started, of every client, is answered `cancelled` ("cancelled by queue.clear") and dropped; the running one goes on; a dropped `job.start` unblocks the queue. Every state |
| `machine.skip_dwell` | immediate | `{skipped}` | ends the dwell (`G4`) being waited out and goes on with the next line: console line, `gcode.batch`, a job (also while `printing`/`paused`; not an abort); nothing dropped, no fault, no abort mark. An idle dwell ends at once; a dwell inside a run of moves is committed in parts of 250 ms as print time reaches it, and skip turns its uncommitted rest into nothing (it ends within about 0.5 s). A dwell not yet reached, a heat wait (`M109`/`M190`) or any other wait is untouched; `skipped: false` then, and nothing is armed for a later dwell (DECIDED 2026-12-03; ksk-autx) |
| `log.get` | read | `{events, more, first_seq}` | a page of the kept event log (500, the `event` topic's), oldest first: `after` (a `seq`), `limit` (default 100, at most 500). Copied under the publisher's short lock; no machine lock, no file access. It shows nothing a subscriber to `event` does not already get; the console log is not served. Values out of range or of the wrong type are `bad-request`; `limit` 0 gives 1; an `after` past the end gives an empty page; a positional `params` array is read as `[after, limit]` (serde's sequence form, harmless, not a supported form) |

**Abort, cancel and the emergency stop.** Three different things:

| | `estop` | `machine.abort` | `job.cancel` |
|---|---|---|---|
| acts on | the machine, whatever runs | the running console or typed command only | the running job only |
| refused | never | while printing or paused (PROPOSED) | without a job |
| motion | halted on every device | a move, homing or probing ends on the abort flag and **faults** the machine (every device halted, homing lost) | stopped cleanly at the job's end of motion |
| heaters | off | off when the operation faults; a heat wait (M109/M190) ends with every target 0 and no fault; otherwise unchanged | off (the job's end) |
| a dwell (`G4`) | ended (the halt) | an idle dwell (nothing moving) is **ended without a fault**: the motion queued behind it is dropped as for a stop request, the line or batch is answered `cancelled`, the machine stays ready (DECIDED 2026-12-03, ksk-gkco); a dwell inside a run of moves faults as an aborted move does | the job's |
| reload, reconnect running | the new machine halted as it comes up | not ended (both are bounded; nothing moves); answered `effect: not-abortable` | n/a |
| queued commands | all cancelled | **kept**: they run next (refused while faulted); `queue.clear` drops them | n/a (nothing queues during a job) |
| latch | set; only a later `machine.recover` clears it | none: `machine.recover` (or nothing, after a heat wait) | none |

A command the command thread has taken but whose operation had not
started when the abort arrived is answered `cancelled` (the queue's
`aborted` mark, read just before the machine is called). An abort after
that read is not lost (K-142): under the same queue lock the daemon takes
an abort hold on the machine (`Machine::hold_abort`) for every abortable
command; it clears an older flag once, and until the command ends nothing
clears the flag, not an operation's start either, so the operation ends
on it (a homing faults; tests `abort_before_a_typed_homing_starts_is_not_lost`,
`abort_before_a_console_homing_starts_is_not_lost`). The hold ends with
the command and clears the flag, so no later command inherits it.
`machine.abort` raises the machine's flag inside the same queue-lock
critical section that sets the mark (`Machine::raise_abort`, an atomic
store; the motion thread is woken after the lock is released), so a
raise always belongs to the command it marked: the next command is taken
under that lock and its hold's clear comes after any raise for the
command before it. A job's hold lasts the whole job (`job.start` runs
the job inside its dispatch); `machine.abort` is refused while printing,
so during a job only `estop` and the shutdown poll raise the flag.
`estop` (the halt-pending marker) stays the only path that always works,
also when the command thread is stuck.

**Reload and the emergency stop** (hazard -> mechanism -> bound):

| hazard | mechanism | bound |
|---|---|---|
| a reload leaves the old machine running or heating | the session is ended through `Machine::shutdown` (heaters off, every device halted, motors released) before the new config is taken, as `session.reconnect` | the shutdown's request timeouts per device |
| an `estop` during a reload applies to no machine | the reload reuses the reconnect path: the stop finds the old machine (halted), or there is none (`pending: true`, latched) and the bring-up halts the new one under the lock that publishes it | estop answered within 0.0 ms of virtual time at 7 instants from 0 to 80 ms into a 130 ms reload (`estop_racing_a_reload_always_ends_halted`); afterwards faulted, heaters 0, no motion, latched |
| a reload clears a stop | the latch is not touched by a reload; a latched daemon halts the new machine | none: only `machine.recover` clears it |
| a broken file stops the printer | the file is parsed before anything is ended; invalid: nothing changes | none |
| a reload during a print | refused while `printing`/`paused`/`connecting` (also from SIGHUP: an event) | none |
| the signal does work in the signal context | SIGHUP only writes to signal-hook's pipe; the signal thread queues the reload through the intake (`DaemonHandle::reload_from_signal`, never blocks) | |
| a burst of SIGHUPs floods the 500-event log (an estop record pushed out) | signals before the intake takes one are one reload (a pending flag, as SIGUSR1); a refused signal reload is logged at most once a second | a burst of 300 gives at most 3 events; 30 over 3 s at most 8 |
| SIGHUP before the signal thread is registered at start | default disposition (terminates), as SIGUSR1 before its registration; a SIGHUP after registration but before the handle exists is dropped | the first moments of start-up only |

No new thread: the reload runs on the command thread, abort, clear and
log on the intake thread (both already guarded by `FatalGuard`); every
wait is the existing one.

**Measured** (virtual time, simulator, in-process clients):

| case | result |
|---|---|
| `config.reload` with a changed config, idle | 130 ms request to answer (session end and bring-up) |
| `estop` at 7 instants across that reload | 0.0 ms worst, request to answer |
| `machine.abort` during a long `G1` | 0.4 ms from the request to the move's answer (`fault`) |

**Tests.** `crates/kiseki-daemon/tests/control.rs`: reload unchanged
(homing and heater target kept), invalid (diagnostics answered, session
untouched, an event), changed (session ended, homing lost, heaters off,
the new config's release timeout in effect); refused while printing (also
from the signal, as an event); from `config-error` (new diagnostics, then
up); while latched (new machine halted, still latched until recover); an
`estop` racing a reload at 7 instants; the SIGHUP path's events. Abort
mid-move (fault, heaters 0, no motion afterwards, the command behind it
still runs, recover without a latch); abort with nothing running; abort
of a heat wait (no fault, targets 0, still homed, device heaters off);
abort during a reload or a reconnect (`not-abortable`, nothing marked);
abort refused during a job; a SIGHUP storm (the log keeps an estop
record); a reload whose new bring-up fails (`reloaded`, no device,
heaters off on the device, one `bring-up failed` event, the retry brings
it up, a second reload or a reconnect leaves `no-device`). `queue.clear` with four waiters of two clients incl. a `job.start`
(each `cancelled`, the running move finishes, the queue free again).
`log.get` paging. `tests/signal.rs` (the real binary): SIGHUP logs
"config reload: unchanged". `kiseki-api`: the round trip of every method,
the fixture.

**Known and left**: the abort window above (ksk-3qge; closed since:
K-142, the late raise for the previous command too); `machine.abort` did not end a dwell (ended since: ksk-gkco, below); `files.list` on the intake thread,
server threads not joined and no CAN test (ksk-2j7t's other items, now
bean ksk-e8bj).


## 15. Slice 3a as built (2026-12-01, ksk-12l3 first half, ksk-e8bj)

The files half of slice 3 and the job journal, on the simulator and
with real sockets; nothing has run against a board (hardware test #225).
Not built here (the second half of ksk-12l3): console G-code lines during
a print (job line injection, decision 7) and immediate heater and fan
changes during a print. User guide: [user/06-running-kiseki.md](user/06-running-kiseki.md),
"Files and jobs". No wire, `kiseki-machine` or `kiseki-gcode`
change; `kiseki-api` gains `files.delete`, `ErrorCode::TooLarge`,
`UploadResult`, `FILES_PATH`, `MAX_UPLOAD` (fixture and `web/` types
updated).

| what | where | behaviour |
|---|---|---|
| `PUT /api/files/NAME` | the TCP port, `server::upload` on the connection's thread | `Origin` rule as the WebSocket (`403` + `refused` for another site's page; no `Origin`: not a browser, taken); name percent-decoded, then checked: one component, no leading dot, no control characters (C0, DEL, C1: a name goes verbatim into events and terminals), at most 255 bytes, a G-code extension (`400`); `Content-Length` required, no chunked body (`400`); above 256 MiB `413` `too-large` before anything is written; the running job's file `409` `state`; `Expect: 100-continue` answered. The body must arrive within 60 s plus 1 s per 100 kB (`server::upload_deadline`; each read also within the 5 s request timeout), else `500` `io` and nothing written: a dripping client cannot hold one of the 64 connection slots for ever. `files::store` writes `.upload-<pid>-<n>.part` in the G-code directory (never listed: leading dot), `fsync`s it, reserves the name (`DaemonHandle::reserve_upload`: refused for the job's file; while held, a `job.start` of the name is refused `state`) and renames it over `NAME`; a short body or any error removes the temporary. Temporaries a crash left behind are removed at the next start (an `info` event). `201` new / `200` replaced, body `{name, size, replaced}`; an `info` event "file NAME uploaded (N bytes)" |
| `GET /api/firmware/request`, `PUT /api/firmware/images` | the TCP port, `server::firmware` and `firmware.rs` on the connection's thread | firmware built on another machine (K-788): the package's own `ks-fw` run as a child (`build-request`, `import --origin`); the token and `Origin` rule of the uploads; at most 128 MiB counted on the bytes received (`Content-Length` or chunked), one upload at a time (`429`), staged in `<data>/firmware-upload/` and removed after, the child stopped at 60 s (`504`); `404 unavailable` outside a release package. As built: `docs/remote-fw-build-proposal.md` section 15 |
| `files.delete {name}` | immediate, on the `daemon-files` thread | the same name rule; a regular file only (a link or a directory: `not-found`); refused `state` for the job's file; answer `{name}`; an `info` event |
| `files.list` | read, now on the `daemon-files` thread | unchanged answer; since `files.list` and `files.delete` are answered by another thread than the intake, their answers can overtake or follow other answers on the same connection: clients match answers by `id` |
| job journal | `DaemonOptions::journal_file` (`kiseki-daemon`: `<data>/job.json`, `job-sim.json` with `--sim`), `journal.rs` | `{version: 1, status: JobStatus, output}` recorded by the command thread at the job's start, on every state change and layer change and at the end (with the kept output), and written by the `daemon-journal` thread: the command thread only puts the newest record in a one-record slot (a record not yet written is replaced, never queued) and never waits for the disk; temporary + `fsync` + rename. `Daemon::shutdown` waits for the last record at most `JOURNAL_FLUSH_MAX` (5 s), after the machine is closed. A journal of another version is unreadable. At `Daemon::spawn`: none -> nothing; a final state -> that `last_job`; any other -> `last_job` `interrupted` with the line, byte, layer and Z last written, `waiting`/`remaining_s` cleared, a `warn` event, written back as `interrupted`; unreadable -> a `warn` event, no `last_job`. The machine comes up as after every start (motors released, heaters off); nothing is resumed |
| the running job's file | `Live::job_file` | set when `job.start` is queued, cleared when it is dropped, refused, fails to open or the job ends |
| `Daemon::shutdown` order | `core.rs` `Daemon::stop` | cancel/abort/halt as before (bounded, 5 s); the intake and publisher are each waited for at most `SHUTDOWN_JOIN_MAX` (2 s; the intake writes the latch file), and one still running gets the machine halted (heaters off, an `error` event) and is left behind; then the command thread closes the session; only then the journal writer (at most 5 s) and the files thread (at most 2 s), which never touch the machine, and are left behind if they hang |
| `Server::shutdown` | `server.rs` | acceptors stop (woken by a connection to themselves), every connection's socket shut down and outbox closed, every acceptor and connection thread joined; `kiseki-daemon` calls it after `Daemon::shutdown` |

**Estop and file I/O** (hazard -> mechanism -> bound):

| hazard | mechanism | bound |
|---|---|---|
| a slow or hung file system delays an `estop` | `files.list`/`files.delete` leave the intake for `daemon-files` (bounded queue, 64); uploads run on server connection threads | `estop` answered and halted within 100 ms of virtual time (the test's bound) while both file requests hang (`estop_is_served_while_a_file_request_hangs`) |
| an upload or delete changes what the running job prints | the in-use check before the body; for the rename a reservation under the state lock (no I/O under it) that refuses the job's file and makes a `job.start` of the name wait-refused until the rename is done; `files.delete` asks the in-use check right before the removal; an open file is never changed by a rename or unlink anyway | the name of a queued or running job is never replaced (a delete racing a `job.start` gives at worst `not-found` when the job opens it) |
| a journal write fails or is slow during a print (an SD card behind a large upload's writeback) | the `daemon-journal` thread writes; the command thread, which feeds the planner, only stores the newest record; a failure is an event, the job goes on | the job never waits for the journal (`a_stuck_journal_write_never_stalls_the_job`: a writer stuck for the whole print, the job runs to `done`) |
| a hung file system (files thread, journal) holds the session, and a heater target, open at shutdown | the machine is closed before the files thread and the journal writer are waited for; both waits bounded | session closed (devices halted, heaters off) within `SHUTDOWN_JOIN_MAX` (2 s) plus the close after the cancel phase, virtual time, with the files thread stuck inside its I/O (`shutdown_closes_the_machine_while_file_io_hangs`); a hung intake or publisher: machine halted after at most 2 s each |
| a `machine.recover` stuck removing the latch file (hung mount) blocks an `estop` or the shutdown | the file is removed with no lock held (the latch is cleared in memory under the state lock first); no file I/O happens under the state lock anywhere (the estop writes the file after its halt and after the lock is released) | `estop` halted and answered within 100 ms of virtual time while the removal hangs (`estop_is_not_blocked_by_a_recover_stuck_removing_the_latch_file`) |
| a corrupt journal keeps the daemon down | read errors and parse errors are events | none |

**Recover against estop, decided by `estop_seq`.** The recover clears
the latch in memory under the state lock only if no stop came after it
was requested, then removes the file without the lock, then looks again.
An estop raises `estop_seq` under the lock before it writes the file. If
the second look sees `estop_seq` unchanged, every later estop raised it
after the removal returned, so its write follows the removal and the
file stays. If it sees a newer one, that estop's write may have come
before the removal: the recover writes the file again and is answered
`fault` ("overtaken by an emergency stop"). Either order ends latched
in memory (the estop set it) and on disk. A crash between the in-memory
clear and the removal leaves the file: the next start comes up latched
(fail safe).

**The journal at shutdown** (DECIDED 2026-12-01): when the disk does not take the
last record within `JOURNAL_FLUSH_MAX` (5 s, counted after the machine is
closed), an `error` event says so and the daemon exits regardless; the
file may then hold an older record (`running`, `paused`), and the next
start reports a job that ended cleanly as `interrupted`. Never the
reverse: records are written in order, newest wins, so `done` is never
reported for a job that did not end. The window is not shrunk further:
the writer already starts on the terminal record as soon as the job
sets it, so the disk has the cancel phase, the close and the 5 s.

In a virtual-time world (`--sim` paced) a real file system call on a
participant stops the world for its length; on the real clock (real
devices) the threads are independent.

**Tests.** `crates/kiseki-daemon/tests/files.rs` (virtual time,
simulated Ender 3): estop served while the files thread is held (a hung
file system); delete refused for the running job's file, allowed for
others and after the job; a restart mid-print (the journal as a killed
daemon leaves it) reported `interrupted` with layer and reason, an event,
the machine `configured`, a further restart the same; a corrupt journal
and a directory in its place do not stop the start, the next job writes a
good one. `tests/upload.rs` (real sockets): new, replaced, percent-encoded
name, `Expect`, another origin, bad names, too large, no length,
chunked, another method, a short body (nothing left behind);
`Server::shutdown` with an idle Unix client, an idle WebSocket and a
stalled upload returns within 2 s, the socket gone, the port closed.
Unit tests: `files::store`/`delete`/`percent_decode`, `journal`.
`tests/server.rs`: the half-closed client now takes the `files.list`
answer in either order. Web: the view's upload, delete and re-list.

**Fix round (review 3a).** Journal writing moved to `daemon-journal`
(finding 1); shutdown closes the machine before waiting on any thread
that does file I/O, every such wait bounded (finding 2); control
characters and over-long names refused (finding 3); the upload body
deadline (finding 4); the upload/`job.start` race closed with the
reservation (finding 5); answer ordering documented (finding 6); journal
version checked, crash temporaries swept (notes 7, 10). Tests:
`tests/files.rs` `a_stuck_journal_write_never_stalls_the_job`,
`shutdown_closes_the_machine_while_file_io_hangs` (with the old order
the heater went off only after the files wait, 2.02 s; no deadlock, the
earlier "deadlocked" note was wrong), `job_start_is_refused_while_its_file_is_renamed_into_place`;
unit tests `server::tests::a_dripping_upload_ends_at_its_deadline`,
`files::tests::names`, `files::tests::sweep_removes_only_upload_temporaries`,
`journal::tests::corrupt_or_unreadable_is_an_error_not_a_panic`;
`tests/upload.rs` control-character names over HTTP.

**Known and left**: the second half of slice 3 (ksk-12l3); an automated
CAN test for `real_source` (needs SocketCAN, which the test environment
does not have: ksk-e8bj stays open for it); no free
space check before an upload (the write fails with `io` and leaves
nothing); the journal carries no printer identity (it lives in the
printer's own data directory; two printers sharing one `--data` would
also share their latch file, so that is not a supported setup); a thread
left behind by a bounded shutdown wait ends with the process, and the
process exits 0 (`main` returns after `Daemon::shutdown` and
`Server::shutdown`; only an `error` event says a thread was left
behind; exit 70 is for a failed thread only); in-process (tests, a
second `Daemon` on the same data directory) a journal writer left behind
can later write the old daemon's record over the new one's journal (the
binary is not affected: reload and reconnect reuse the same core); the
command thread's join at shutdown is not bounded (a command thread stuck
in the disk, e.g. a recover's latch removal on a hung mount, holds the
shutdown after the machine has been halted by the poll loop; a second
SIGTERM exits 130 at once); an `estop`'s answer comes after its latch
write (the halt never waits for the disk; a hung mount delays the answer
and later intake work, not the halt); names may contain Unicode format
characters (bidi overrides, zero-width), which can reorder a name in a
terminal: a choice, only control characters are refused.

**Delta fix round (review 3a-delta).** Finding 1: the late-intake halt
branch is tested (`shutdown_halts_the_machine_when_the_intake_misses_its_bound`,
test hooks `hold_intake` and `hold_close`: the heater goes off at 2 s
while the close is held; fails with the halt removed). Finding 2: the
latch file is removed outside the state lock with the race above
(`estop_is_not_blocked_by_a_recover_stuck_removing_the_latch_file`, hook
`stall_latch_remove`; with the removal under the lock the virtual world
deadlocks). Finding 3: `shutdown_closes_the_machine_while_file_io_hangs`
watches the simulated heater and asserts it was off within 500 ms of the
shutdown's start, before the files wait. Finding 4: the journal at
shutdown above, an `error` event on a missed flush. Notes 5 to 7: a
comment at the journal notify, the known-and-left items above.

## 16. Slice 3b as built (2026-12-01, ksk-12l3 second half)

Console G-code lines during a print and immediate heater and fan
changes, on the simulator only (hardware test #226). No wire, machine or
`kiseki-api` change (the existing error codes cover every answer); the
runner change is in `kiseki-gcode` `job` (`JobHandle::inject`,
`drop_injected`, `InjectError`, `INJECT_BOUND`), the daemon change in
`kiseki-daemon` `core` (`inject_console_line`, `console_answer`).

**Path.** A `gcode.run` that arrives while the summary is `printing` or
`paused` does not go to the command queue (the command thread is inside
`Job::run`): the intake hands the line to the job's handle with an answer
callback and returns. The runner runs the waiting lines, in arrival
order, at each of its looks at the flags: before every file line, every
100 ms while pausing (draining), while paused and while it waits in a
job's M109/M190. Each line is answered when it has run, to the client
that sent it, and published on the `console` topic like any console line;
its output never goes into the job's output. Typed `machine.*` calls and
`job.start` stay refused `state` during a job. Refused `state` also
while the job is starting (`job.start` queued, the job not yet running),
while it is cancelling, and while the emergency stop is latched.

**Ordering.** A console line takes effect at the **planning point**:
after every line the job has already handed to the machine (up to the
lookahead window and commit horizon, about 2 s of motion), not at the
nozzle's current position. The exceptions are heater and fan changes,
which act at once (below). Lines from several clients run in the order
the intake received them.

**What a console line may do during a job** (the same rule printing and
paused; everything else is refused `refused`, nothing done):

| line | effect |
|---|---|
| `M104`, `M140` (no wait) | `Machine::set_temperature` at once (not queued at the planning point). While printing (running or pausing), a target below the extrusion minimum for the extruder's heater is refused: the next extruding move would fault the machine (cold extrusion at commit). Paused, any target is allowed |
| `M106`, `M107` | `Machine::set_fan` at once, the same fan rule as the file's `M106` (`P` index among the manual fans, else `part`) |
| `SET_FAN FAN= SPEED=` | `Machine::set_fan` at once, as `M106` (a fan bound by `with-motors` or `cool`, or an unknown fan, refused; DECIDED 2026-12-03) |
| `SET_HEATER_TEMPERATURE HEATER= TARGET=` | `Machine::set_temperature` at once, with the same extrusion-minimum refusal as `M104` while printing (ksk-3wzc) |
| `TURN_OFF_HEATERS` | `Machine::turn_off_heaters` at once when paused; while printing (running or pausing) refused, nothing changed, when the extruder's heater has an extrusion minimum (0 °C would fault the next extruding move): pause or cancel instead (ksk-3wzc) |
| `M105`, `M114` | report (M114 in the job's coordinates) |
| `M220`, `M221` | change the speed and flow factors: the stated intent of those lines during a print; they apply from the planning point on and stay until something writes them again (a later `M220`/`M221`, `factors.set`) or the job ends. Since K-685 the factors are one shared cell of the daemon session, also written by `factors.set`, and every job resets them to 100 % at its start and its end ([explicit-actions-proposal.md](explicit-actions-proposal.md) section 5) |
| `SET_LED` | queued at the planning point, as from the file |
| comments, blank lines, `G21` | nothing, answered with no output |
| `M109`, `M190`, `TEMPERATURE_WAIT` | refused: a blocking wait from the console would hold the job. Use `M104`/`M140` and watch the temperature |
| moves (`G0`/`G1`), `G28`, `G92`, `G90`/`G91`, `M82`/`M83`, `M17`, `M18`/`M84`, `M400`, `M999`, `G4`, `Z_TILT_ADJUST`, `BED_MESH_*`, `SET_PRESSURE_ADVANCE`/`M900`, `SET_INPUT_SHAPER`, unknown commands | refused. They would move the toolhead away from the job's path (a paused job resumes from where it stopped, so no console move may run while paused either), change the job's modal state (G90/G91, M82/M83, G92 offsets, feed) or its position, or end it (motors released, homing lost). Parking and filament changes while paused are a later feature |

So no modal state leaks into the job: only `M220`/`M221` change what the
job plans, on purpose (through the shared factors cell, which the job
resets at its start and end, so a console `M220 S50` before a print is
undone by the print); the console's modal state is untouched and, as
before, the console's interpreter is replaced by the job's when the job
ends.

**Heaters: the safety argument** (hazard -> mechanism -> bound):

| hazard | mechanism | bound |
|---|---|---|
| a console target change is late (after the queued motion) | `set_temperature`/`set_fan` on the runner thread at its next look, not `queue_temperature` | the next gap between file lines: a line is accepted once the planner has room (back-pressure of the 2 s queue), so at most about one queued move; tested under 250 ms of virtual time with over 500 ms queued |
| a later file `M104`/`M106` queued before the console line overrides it | not prevented: a target the file queued before the console line still applies when print time reaches it (the file is the print's plan) | the queue's ~2 s |
| the console cools the hotend mid-print and the job extrudes cold | below the extrusion minimum: refused while printing; while paused allowed, then on resume the extruding move is refused at queue time (the job ends `failed`, motion stopped, heaters off) or, if the target reaches commit, the unchanged cold-extrusion check faults the machine (docs/thermal.md "Cold extrusion at commit time") | unchanged |
| the console turns off the heater a job's M109 waits for | refused for the hotend while printing (below the extrusion minimum, the wait included); the bed, or the hotend while paused in the wait: the runner's wait ends the job `failed` ("turned off while waiting"), as before | 100 ms |
| the console changes the target a job's M109/M190 waits for | the wait follows the live target (DECIDED 2026-12-01, "Console targets during a file's wait" below); a hotend target below the extrusion minimum is refused unless paused; set while paused, the first extruding move after resume is refused at queue time (job `failed`, nothing extruded, machine not faulted) | the wait's own timeout |
| runaway, sensor faults, device-side limits | unchanged: the console line goes through the same `Machine` calls as an idle console; nothing bypasses the thermal monitor or the device limits | unchanged |
| a line runs after an emergency stop | the stop halts first, then drops the waiting lines (each `cancelled`); a line the runner takes in between meets a faulted machine (`fault`); refused `state` while latched | none |

**Console targets during a file's wait** (DECIDED 2026-12-01). The file's
`M109`/`M190` waits for the heater's live target, not the number in the
file. A console `M104`/`M140` during the wait therefore changes what it
waits for: a higher target makes the wait longer, a lower one ends it at
the console's temperature, and the job then prints at that temperature
until the file sets one again. Waiting for the file's own number instead
would hang once the console lowered the live target. The corner cases
are defined: during the wait the job is running, so a hotend target below
the extrusion minimum (`M104 S0` too) is refused as while printing; the
bed turned off (`M140 S0`) ends the job `failed` ("turned off while
waiting"); paused inside the wait, a cooling target is allowed and on
resume either ends the job the same way (`S0`) or the wait completes at
the low target and the first extruding move is refused at queue time
(job `failed`, nothing extruded, the machine not faulted). Tests:
`console_target_during_the_files_wait_is_followed`,
`cooling_while_paused_in_the_files_wait_fails_the_job_cleanly`,
`bed_turned_off_during_the_files_wait_fails_the_job`.

**Control with lines waiting.** `job.cancel`: the runner cancels before
it looks at the lines; every line still waiting, and any line given after
the job's final state, is answered `cancelled` ("the job ended ..."). A
pause or resume does not touch them (they run while pausing and paused).
`estop`: after the halt the waiting lines are answered `cancelled` and
counted in the answer's `dropped`. `queue.clear`: the waiting lines are
dropped like queued commands (`cancelled`, counted in `dropped`).
`machine.abort` stays refused during a job (no injected line blocks: the
allowed set has no wait). At most 16 lines wait (`INJECT_BOUND`); one more
is answered `busy`.

**Clients.** `ks --daemon gcode LINE` works during a print and
while paused (the same call); the web `#/control` console stays usable and
its header lists what a job accepts.

**Tests.** `crates/kiseki-gcode/tests/integration/job_console.rs` (simulated Ender 3,
virtual time): lines in order mid-print, every refused line refused and
the job's end (motor steps, E, moves, lines, modal state, output count)
identical to the same job without them; `M106`/`M104` act within 250 ms
with more than 500 ms queued; while paused: a cooling refused while
printing is allowed, fan and M114 run, a move is refused, the toolhead
stays put, resumed the job ends on the plain job's motor steps; the bound
(`busy`), a drop, a cancel with a line waiting and a line after the end.
`crates/kiseki-daemon/tests/daemon.rs`: `console_lines_during_a_print`
(answer to the sender, the `console` topic to another client, the fan in
the state at once, refusals), `estop_and_queue_clear_with_console_lines_pending`
(every line answered, the stop halts, refused while latched), and
`pause_resume_and_typed_calls_refused_while_printing` (M114 while
printing and paused, a move refused while paused, typed calls refused).

**Fix round (review 3b).** Finding 1: the wait following the live target
is kept and documented (above), with tests of the corners. Finding 2: the
intake decides a `gcode.run`'s route (queue, job, refused) and its reason
under one look at the live state (`console_route`), so a job ending in
between no longer gives "the job is starting"; a job that has ended but
is not yet cleared answers the line `cancelled` ("the job ended").
Finding 3: `job_console.rs`
`lines_waiting_at_a_halt_are_answered_once_and_never_run` halts the
machine with five lines waiting (given on the runner thread, so certainly
waiting), with and without the drop: each answered once, in order, none
run, every heater target and fan 0. Daemon level:
`shutdown_with_console_lines_waiting_answers_each_once` (the 3a-fix
shutdown order) and `control.rs`
`reload_while_printing_with_console_lines_waiting` (`config.reload` and
SIGHUP are refused while printing, so a reload never ends a job; the
lines run and are answered once). Notes: `M221`'s 1 to 1000 % range is
kept (as from a file), stated in the user guide; answers on the runner
thread: `Sink::send` documented as non-blocking (both sinks only queue).

Typed `fan.set` and `heater.set_target` no longer go through the job
injection (K-683): they are output actions on the `daemon-actions` thread
in every state, a job printing or paused included
([explicit-actions-proposal.md](explicit-actions-proposal.md) section 6).
The runner's allow-list keeps its `SET_FAN`/`SET_HEATER_TEMPERATURE`/
`M104`/`M106` rows for console lines, with its own extrusion-minimum rule
(any target below the minimum refused while printing); an action is
refused only when it takes the target from at or above the minimum to
below. "The file is the print's plan" above stands (user, 2026-12-12):
a target the file queued before an action still lands at its print time.

**Known and left**: a console change does not remove a target the file
queued before it (bean ksk-a82d); pressure advance tuning (`M900`,
`SET_PRESSURE_ADVANCE`) and parking or filament moves while paused are
refused (later features); the injected-line count is not in the state
document.

## 17. Printer diagnostics in the state document (2026-12-03, ksk-5mvm; simulator only)

User decisions of 2026-12-03 (`docs/decisions.md` "Printer diagnostics
in the state document"): the daemon keeps these facts, clients only
decide what to print; they are refreshed at the periodic rate or on an
explicit request and never cause a state push by themselves.

**Where.** The publisher already looks at the machine every
`STATE_INTERVAL` (250 ms) with one `Machine::try_status` (never waiting
for the lock) and rebuilds the document on every look, whether it sends
it or not; `state.get` answers from that document. So the diagnostics
are one optional object `diagnostics` in the same `StateDoc`, built from
the same look: `Machine::status` now also carries the motors (as
`Machine::position`), the motor-frame toolhead, the mesh readout and each
link's hub counters, all computed under the lock that look already
holds, so the lock is held no longer in any way that matters (a few
float operations per motor); the only lock added under it is the hub's
short counter lock for the link counters (a copy, never held across a
link write, taken in the same order as telemetry takes it). The motor
positions are read once per look, so the motor position, the stepper
lines and the mesh readout describe the same point, also mid-move. The simulator's
figures come from a closure the link source hands over (`Links::sim`),
called by the publisher outside the machine lock. The decision to send
is `same_but_time`, which now ignores `diagnostics` as it ignores `t_s`
and `machine_age_s`: a document whose only difference is a diagnostic
figure is stored (so `state.get` sees it) and not sent. A document sent
for another reason carries the diagnostics of that look. No new method:
an explicit `state.get` returns the values as of the last look (at most
one period old while the machine lock is free; the publisher cannot
look while a command holds the machine (a homing), so then it can be
seconds old: clients read `machine_age_s`, which gives the real age,
exactly as for the rest of the machine part). Nothing here sits on
the intake or in front of an estop.

**Fields** (all additive, `serde(default)`, so an older client parses):

| where | field | unit / meaning |
|---|---|---|
| `machine.devices[]` | `drivers_unreleased` | faulted: release started, not confirmed (a change: pushed) |
| `heaters[]` | `control` | controller name (`bang-bang`, `model`, ...) |
| `fans[]` | `forced` | full power because of its heater link (a change: pushed) |
| `diagnostics.devices[]` | `clock_ppm`, `clock_uncertainty_us`, `clock_samples` | clock model: ppm against nominal, µs now, samples in the model |
| `diagnostics.devices[].link` | `sent_messages`, `sent_bytes`, `received_messages`, `received_bytes` | host relay hub counters since bring-up: messages written (client, stop, alive), bytes of client messages before framing, datagrams and bytes read |
| `diagnostics` | `clock_samples` | background clock samples since bring-up |
| `diagnostics.heaters[]` | `c_per_code` | °C per ADC code at the current temperature |
| `diagnostics` | `motor_position` | toolhead in the motor frame (bed mesh in force not removed), mm; `null` unhomed |
| `diagnostics` | `mesh` | with a mesh in force: `x`, `y`, `logical_z`, `motor_z`, `mesh`, `fade` (`motor_z - logical_z == mesh * fade`), at `motor_position` (the same snapshot of the live motor positions, also mid-move) |
| `diagnostics.motors[]` | `stepper`, `device`, `index`, `usteps`, `mm` | whole microsteps and machine-frame mm (predicted from the streams while a run streams) |
| `diagnostics` | `sim_toolhead` | `--sim`: the simulated toolhead from the emitted microsteps, mm (its Z has the simulator's own origin) |
| `diagnostics` | `can_bus.frames` | `--sim` with a simulated CAN bus: every frame on it since the simulator started |

No bus load in the state document (a cumulative load has no meaning, and
USB or SocketCAN cannot know one). Run statistics: `gcode.batch` with
`stats` adds `heaters` (`HeaterHold`, over the batch only: `target`,
`min`, `max`, `samples` of the last target that settled in the batch with
only the batch's readings, `earlier` targets settled before it,
`settled_now`, `temp` and `target_now` at the end; no entry for a heater
with no non-zero target in the batch or no reading),
`links` (each device's counters over the batch) and `can_bus` (`frames`,
`bit_rate` 1000000, `load` over the planned motion at 125 bits per
frame, an upper bound since every frame of the batch counts; simulated
bus only); a finished job's `last_job.heaters` carries
the same hold summary.

**Tests** (virtual time): `kiseki-printer/tests/integration/diagnostics.rs`
`diagnostics_alone_never_push_state_and_state_get_is_fresh` (Ender 3,
homed and idle for 10 s: the clock samples and link counters in
`state.get` grow; every `state` notification differs from the previous
one in more than diagnostics (the only other change is the heaters' room
temperature creeping); with the heaters also ignored the documents at
both ends are equal; a move pushes with the motor and simulated
positions of that moment) and
`trident_diagnostics_mesh_microsteps_can_bus_and_batch_stats` (Trident
on a simulated CAN bus with a bed mesh: `motor - logical = mesh x fade`,
the motor-frame Z offset, microsteps, bus frames, control modes and
resolution, the verbose text; a heated batch: link counters, bus load,
the hold at 60 °C; mid-move, the mesh readout at the motor position
shown), `hold_summary_is_per_batch` (Ender 3: no heater touched, one
target settled, a second batch without the first's readings, a second
target not reached); `core.rs` `diag_tests::diagnostics_are_not_a_change`;
`kiseki-printer/tests/integration/oneshot.rs` (the hold line after a job's end
line); `text.rs` and `client.rs` unit tests. Not on hardware: the
hwtest beans that read these figures (038, 065, 145, 146, 180) name the
commands.

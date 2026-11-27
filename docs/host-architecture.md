# Host architecture

Status: partly implemented. `crates/bullet-host` (client, clock model,
streamer, mirror, dynamic calls, relay hub, triggered moves) and the first
machine slice (`crates/bullet-config`, `crates/bullet-machine`,
`crates/bullet-gcode`, `bullet-cli --config`) exist; the sections "Link
threads", "Layering (implemented)" and "Machine (implemented)" describe
code. Everything else is the agreed direction for the host daemon (DESIGN):
no daemon process, no object model, no API server, no Python, no
lookahead planner yet.

## Shape

- One Rust daemon per printer host, on a small Linux machine.
- Talks to multiple devices, one point-to-point link each
  ([protocol.md](protocol.md)).
- G-code parsing, kinematics and motion planning run here; devices only get
  per-motor segments, pin schedules and sensor configuration.

## Two timing domains, split at the planner

- **Command time**: sequential processing of commands (G-code, API calls,
  macros). Python extensions may run here.
- **Print time**: after the planner. Rust only, on dedicated threads:
  segment generation, streaming under credit, clock sync, device
  supervision. No Python on this path.
- Python per-move hooks are allowed upstream of the planner, batched
  ([extensions-and-api.md](extensions-and-api.md)).

## Link threads (implemented: `bullet_host::relay::Hub`)

- Every device link is split into a send and a receive half
  (`bullet_link::SplitLink`, all link types). Per link the hub runs a
  **reader thread** (blocks on receive, timestamps each datagram right after
  the read, runs the stop/keepalive relay table, hands the rest to that
  device's `Client`) and a **priority writer thread** (writes queued
  prebuilt stop/alive messages).
- Client threads (planner side: streamer, requests, clock sync) write
  directly on the caller's thread under the link's send lock, first writing
  any queued priority messages. A stop therefore waits behind at most the
  one write in progress on its own link (bounded by the link's write
  timeout) and earlier stops, never behind another link or an alive; a
  stalled link blocks only its own writers.
- Reader-to-client inbox bounded (1024, oldest dropped, counted). A link
  error or a dead link thread marks the link failed; its client then sees
  errors (how the supervisor reacts to a failed link: OPEN with the fault
  policy). Details and the worst-case numbers:
  [triggered-stops.md](triggered-stops.md), "Relay over real links".
- Optional `SCHED_FIFO` for the hub threads (`HubConfig::rt_priority`, off
  by default, degrades to normal scheduling without the privilege).
- The daemon is expected to put every device behind a hub (one reader per
  link is also what device supervision needs).

## Layering (implemented, PROPOSED)

```
 bullet-cli --config (front end)      bullet-gcode (G-code subset -> Machine calls)
                      \                /
                bullet-machine::Machine            -- core API of the machine
                  | bring-up, supervisor, state, positions, homing
                  | kinematics -> planner -> per-motor segments
                bullet-host (Client, Hub, trigger::run, tmc2209, clock)
                  |
                links (serial, CAN, in-memory simulator)

 bullet-config (printer config, validated against bullet-board files)
 bullet-kdl (shared strict-KDL machinery of both file formats)
```

* `bullet-config` is pure (files in, typed config out), no I/O to devices.
* `bullet-machine` is the core of the planned daemon: every G-code
  command maps to one `Machine` method (`move_to`, `home`, `enable`,
  `disable`, `position`, `recover`, `shutdown`), so the future API layer
  calls the same methods. Its kinematics and planner modules are pure
  functions (tested without devices).
* `bullet-gcode` keeps only modal state (G90/G91, F) and parses words.
* The simulator printer (`bullet_machine::sim`, feature `sim`) builds
  `bullet-sim` devices from the config's board files.
* Command time vs print time: today one caller thread runs commands
  synchronously and the machine streams a move under its lock; there is
  no queue between them yet (each command waits for its move to finish).

## Machine (implemented)

Code: `crates/bullet-machine/src/{machine,homing,planner,kinematics}.rs`.

### State machine

```
 Disconnected --connect--> Connected --configure--> Configured --enable--> Ready
                                ^                        ^   <--disable--   |
                                |                        |                  |
                                +------ recover ---------+---- recover -----+
                                                 Faulted <---- any fault ---+
 any state --shutdown--> Shutdown (final: halt, release all motors)
```

* **connect** (`Machine::connect`): opens every device link behind one
  relay hub (`Hub`, reader + priority writer thread per link), identifies
  (schema hash, protocol version, queue depth), then checks against the
  config: **board hash** (`DeviceInfo::board_hash` must equal
  `Board::hash()` of the board file the config names; mismatch:
  `BoardMismatch`, "rebuild the firmware from that board file and flash
  it"), link kind (`LinkMismatch`), every used motor and input index exists
  (`MissingResource`), queue depth >= 4 and a stop-group slot, each
  stepper's driver (TMC2209 at the board file's address, or none:
  `DriverMismatch`). Clocks synced (24 samples). A device that does not
  answer identify: `NoAnswer` (after the 500 ms request timeout).
* **configure**: releases any motor left enabled by an earlier session,
  then `tmc2209::setup` per stepper from the config (current, hold
  fraction, microsteps, chopper, interpolation; verified; then the
  device's "configured" flag). A driver that does not answer:
  `DriverSetup { stepper }`, the machine stays Connected.
* **enable** energises every configured motor and waits `ENABLE_SETTLE`;
  **disable** releases all and clears homing (released motors can be
  moved by hand).
* Moves and homing need **Ready**. A move refuses unhomed axes
  (`NotHomed`) and targets outside `position-min..position-max`
  (`OutOfLimits`).

### Faults (simplest safe policy, PROPOSED)

* Any device fault event, a failed link (`Hub::link_failed`), a device
  that stops answering (a clock sample or request times out), a move that
  does not end exactly at the mirror's position, or any error while a move
  is being sent: **the machine faults**. It sends `halt` to every reachable
  device first (all requests out, then the replies), loses homing, and
  enters `Faulted(reason)`. Drivers keep their enable state (a halt keeps
  Z holding).
* While faulted every motion command fails with `Faulted`.
* **recover** (`M999`): clears every device's fault, waits until every
  motor is idle, re-reads every position (re-anchor), re-syncs clocks and
  goes to Ready (all motors still enabled), Configured (released all if
  some were not) or Connected (a driver lost its configuration). It fails
  and stays faulted while a link is lost or a device does not answer.
  Homing stays lost. A lost link needs a new machine (the host does not
  reattach).
* A homing approach that simply does not trigger is **not** a fault (the
  move ended at rest): the axis stays unhomed, the machine Ready.
* Measured on the simulator: a device that vanishes mid-move (muted) is
  noticed by its next clock sample's timeout, about 1 s after it vanished
  (0.5 s request timeout plus up to one sample interval); the other
  devices are halted at once then. Faster detection (device keepalive for
  moves, shorter request timeout): bean.

### Clock maintenance (PROPOSED)

* A background service thread samples every device's clock every
  `clock_interval` (100 ms) while the machine is idle and polls events
  (faults) and link state. It only `try_lock`s the machine, so it never
  waits for an operation; an operation in progress (a move) runs the same
  service pass from its own wait loop. A model is therefore never older
  than about 100 ms, which satisfies the triggered-move `ClockPolicy`
  (1 s, 250 µs) and the move check (same values, `MachineOptions`) without
  explicit re-syncs; the re-sync in those checks remains as a backstop.
* With the 64-sample window that is 6.4 s of history (lower-RTT half
  used).

### Host liveness and the device host-loss timeout (PROPOSED, 2026-11-27)

Every device releases its drivers after its host-loss timeout without a
host message (protocol 9, [protocol.md](protocol.md) "Host-loss
watchdog"; default 5 s, minimum 1 s). The printer config sets it per
device (`host-loss-timeout`, [config.md](config.md)); `Machine::connect`
sets it on each device right after identify and checks the reply. A
healthy host must keep **every** device fed, also those an operation does
not involve. Sources of traffic, and the gaps found and fixed:

* Idle, `sleep`, G4 dwell, a blocked stdin read in the interactive CLI:
  the background clock service (a clock request to every device every
  100 ms; it runs whenever the machine lock is free). Nothing to fix.
* Moves (`execute`): the wait loop runs the service pass for all devices.
  Nothing to fix.
* Driver setup (`Machine::configure`, holds the lock for the TMC setup of
  every stepper): **gap**, a device waited for all other devices'
  setups. Fixed: a service pass between steppers.
* Triggered moves (homing; `bullet_host::trigger::run`, holds the lock for
  the whole approach): **gap**, the wait loop only received, so with a
  local trigger no device heard from the host for the whole move (a 3 s
  homing approach tripped a 1 s timeout on both devices in the machine
  test). Fixed: a fire-and-forget clock request to every device every
  `HOST_ALIVE_INTERVAL` (250 ms) during the wait.
* Streaming (`motion::Streamer`, also the raw CLI `move`/`stream`):
  **gap**, during a long segment nothing may be due for seconds. Fixed:
  the same 250 ms fire-and-forget clock request.
* `Machine::connect` itself: devices connected later delay the earlier
  ones only by their identify and clock sampling (well under 1 s).
* Dropping the `Machine` (host exits) halts every device but leaves the
  drivers enabled; the devices release them at their timeout.
  `Machine::shutdown` releases at once.

Tests: `crates/bullet-machine/tests/host_loss.rs` (1 s timeout on both
devices of the CoreXY example: 3.5 s idle, 3.5 s dwell, a 4.5 s homing
of X with the toolhead device uninvolved; no fault, nothing released),
`crates/bullet-host/tests/host_loss.rs` (streamer over a 3 s segment with
a 1 s timeout; device-side expiry, off, disconnect, reconnect).

### Moves (single move to rest, PROPOSED)

* `move_to` plans a straight toolhead move from rest to rest
  (`docs/motion.md`, "Planner"), maps it through the kinematics to every
  motor's integer microstep target (aimed at the middle of the microstep),
  builds each motor's 3 order-2 segments per device (phase lengths in that
  device's motion ticks from its fitted clock rate), checks they fit the
  queue, and sends every motor's whole move with one host start instant
  (`lead`, 100 ms ahead) converted to each device's tick through its clock
  model. It then services the devices until the planned end and checks
  every motor stopped exactly at its mirror end position (bit-exact).
* Consecutive moves each start after the previous one ended (a new stream
  on idle motors): there is a pause of about `lead` between moves. A
  continuous queue of moves (one stream across moves, released planned to
  rest) belongs with the lookahead planner (bean).
* Measured on the simulator (two devices at +90 / -130 ppm, symmetric
  0.3 / 0.8 ms links, time scale 0.5): start skew between the devices'
  first samples 0.4 to 5.6 µs (stated bound = sum of both clock models'
  uncertainty at the start instant, 58 to 77 µs); end skew up to 74 µs,
  under one motion tick (phase lengths are whole motion ticks of each
  device).

### Homing (implemented)

`crates/bullet-machine/src/homing.rs`: per axis from the config: (Z with
`xy-position`: move there; needs X and Y homed), fast approach (at most
1.5 x travel; already triggered: back off 2 x retract once), retract, slow
approach (at most 2 x retract), retract to `position -/+ retract`
(absolute, so overshoot does not stay). Each approach is one
`trigger::run` with every motor of the axis in the stop group (CoreXY:
both A and B for X or Y; Z: all Z motors, stopping on one motion tick of
their device) and the sensor on any device (host relay with keepalive
when it is another one). The reference is each motor's whole microstep at
the trigger tick (mirror); motors that move only this axis (cartesian,
every gantry Z motor) are referenced individually, coupled ones (CoreXY)
by a shift along the axis. ClockQuality refusals are retried 3 times.
Outcomes: `NotTriggered` -> `Homing` error ("did not trigger within N
mm"), already triggered after backing off -> `Homing` error ("stays
triggered"), `Fault`, `StopUnconfirmed`, `StoppedAtDeadline` and any
triggered-move error -> machine fault. Measured (simulator): local
endstops reference error 0 µsteps; relayed toolhead Z probe with 1.0 /
1.5 ms links: stop latency 2.7 to 2.8 ms, stated uncertainty 0.10 to 0.13
µm, error vs simulated truth +0.5 µstep (1.25 µm) every time, which is
the simulated gantry's quantisation (the mean of four motors, two
inverted, rounding in opposite directions), inside the stated bound
(uncertainty + 1 µstep + one tick of travel).

## Object model

Printer state is a tree of named objects (motors, heaters, sensors,
extension objects). Object state is published generically to the API layer.

## Supervisor and faults

- A supervisor owns device lifecycles and receives typed faults (from
  devices: `bullet_proto::Fault`; plus host-side faults such as clock loss or
  position mismatch).
- Halts go through the host; an optional idempotent CAN broadcast (group
  number + sequence) accelerates them.
- Device underrun is a fault that stops the device, because moves are
  synchronised across devices.
- The host does not reattach to running firmware: on host restart, firmware
  resets.
- Detailed fault policy (which faults pause the job, which shut down,
  recovery flow): OPEN.

## Methods: queued vs immediate

- Queued methods take effect in print time order (e.g. a move, a fan change
  synchronised with motion).
- Immediate methods act now (e.g. e-stop, status queries).

## Buffer horizon

The host keeps only a bounded amount of planned motion in flight to devices,
and releases only motion planned to rest, so any stop of the input can end
cleanly. Horizon length: OPEN.

## Clock

The host owns time. Each device has a clock model (required, no fallback);
host time converts to each device's tick counter
(`crates/bullet-host/src/clock.rs`). Cross-device sync target 25 us is a
placeholder.

## Builds

- Python is required on the host for normal builds; a Python-free build
  exists for core testing.
- Native Rust extensions are crates compiled into a custom host build.

## OPEN

- Where lookahead, junction blending, input shaping and pressure advance
  sit (bean blt-8pad); the planner seams are described in
  `crates/bullet-machine/src/planner.rs`.
- Command queue between command time and print time (moves are
  synchronous today).
- Performance targets (step rate, host CPU, CAN bandwidth). The author has
  hit Klipper's step-rate, "timer too close", host CPU and CAN bandwidth
  limits; no numbers set.
- Where the host gets chip capability data (see bean blt-epcd and
  [board-definition.md](board-definition.md)).
- Whether the daemon keeps the synchronous `bullet_host::Client`. With the
  hub, a `Client` is only the request/response and event side of one link;
  several planner-side threads sharing one device link is not designed yet.

# Host architecture

**DESIGN, NOT IMPLEMENTED.** Only `crates/bullet-host` (client, clock model,
streamer, mirror, dynamic calls, relay hub, triggered moves) exists.
Everything below is the agreed direction for the host daemon, except
"Link threads", which describes what exists.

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

- Performance targets (step rate, host CPU, CAN bandwidth). The author has
  hit Klipper's step-rate, "timer too close", host CPU and CAN bandwidth
  limits; no numbers set.
- Where the host gets chip capability data (see bean blt-epcd and
  [board-definition.md](board-definition.md)).
- Whether the daemon keeps the synchronous `bullet_host::Client`. With the
  hub, a `Client` is only the request/response and event side of one link;
  several planner-side threads sharing one device link is not designed yet.

# Overview

What Kiseki is, why it exists, how it is split, and the vocabulary used in the
other docs. Decisions are indexed in [decisions.md](decisions.md).

## What

A 3D-printer control stack: Rust firmware for microcontroller boards plus a
Rust host daemon on a small Linux machine. Feature baseline is Klipper/Kalico
(what a user can do), not their design or code. Clean-room: never read or port
Klipper, Kalico, Marlin or grbl code. Licence MPL-2.0.

## Why

For the author's own machines and for the community. Klipper pain points that
motivate a new stack:

- Decaying, memory-unsafe Python/C codebase.
- Host and firmware performance limits as printers get faster (step rate,
  "timer too close", host CPU, CAN bandwidth). Concrete targets: OPEN.
- Poor error handling.
- No real extension mechanism: extensions reach into internals.

## Baseline requirements

- Firmware/host split; the host is a small Linux machine.
- Rust for firmware and the core host.
- Kinematics and G-code on the host. Firmware only executes timed actions.
- Transport-abstract protocol: USB/serial, CAN, eventually EtherCAT.
- Multiple firmware devices per host.
- Host extensible in Python; firmware extensible in Rust.
- Host exposes every operation through an API; web and touchscreen front ends
  are separate programs on top of it.
- Must run on boards people already own, including classic CAN at 1 Mbit/s.

## Architecture

```
 front ends (web, touchscreen)            -- separate programs, front-end API
        |
 host daemon (Rust, one process)          -- G-code, kinematics, planner,
   command time | print time              -- object model, supervisor,
        |                                    Python extensions
 per-device link (USB / CAN / ...)        -- reliable ordered datagrams
        |
 device firmware (Rust, Embassy)          -- step generation, pins, sensors
```

Implemented today (hardware-free spike): protocol crate, CAN framing, a
device core that runs in a simulator, a host library that syncs clocks and
streams motion bit-exactly, a CLI, a board-definition loader, and a first
machine layer (printer config, bring-up, cartesian/CoreXY kinematics, a
print-time queue with lookahead, homing, heaters, probing, Z tilt, bed mesh,
a G-code layer with print jobs), all proven on the simulator. The host
daemon (object model, extensions, API) is DESIGN only; see [host-architecture.md](host-architecture.md).

### Motion split

The host plans everything and sends each motor a stream of polynomial
segments (order <= 3, fixed point, microsteps over device motion ticks). The
device evaluates them with the shared integer evaluator and generates steps.
Position is never sent per segment; host and device stay bit-identical because
they run the same integer arithmetic. Details: [motion.md](motion.md),
[protocol.md](protocol.md).

### Timing domains

- **Device time**: each device has a free-running tick counter (`u32` on the
  wire, wraps). All scheduled actions are absolute device ticks.
- **Host time**: the host owns time. It keeps a clock model per device
  (offset + rate, least squares over `GetClock` exchanges) and converts host
  time to each device's ticks. A clock model is required for every device.
  Code: `crates/kiseki-host/src/clock.rs`.
- **Host-internal** (DESIGN): command time (sequential, Python may run) and
  print time (Rust-only dedicated threads), split at the planner.

Cross-device sync target: 25 us, a placeholder, not measured.

## Glossary

| term | meaning |
|---|---|
| device | one microcontroller running Kiseki firmware, reached over one link |
| link | point-to-point transport carrying reliable ordered datagrams (`kiseki_link::Link`) |
| tick / device tick | one count of the device's free-running counter (`Capabilities::tick_rate_hz`) |
| motion tick | the evaluator sample period, `Capabilities::motion_tick_ticks` device ticks |
| segment | one polynomial piece of one motor's trajectory, `WireSegment` |
| stream | a run of segments on one motor from a start segment to an end segment |
| credit | free slots in a motor's device queue; the host never sends more |
| mirror | host copy of a motor's evaluator state, bit-exact with the device |
| fault | typed device error (`kiseki_proto::Fault`); `StopMotion` and above latch |
| halt | stop motion now, discard queues; does not clear a fault |
| clear-fault | re-arm a faulted device |
| schema hash | FNV-1a-64 identifying the exact protocol schema (`SCHEMA_HASH`) |
| board definition | `<id>.board.kdl` file describing a board's MCU and pins ([board-definition.md](board-definition.md)) |
| `constrained` | optional per-board flag for very small chips; what it disables is undefined |
| core feature | a built-in that cannot be expressed through the extension API |

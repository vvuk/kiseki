# Overview

What Kiseki is, why it exists, how it is split, and the vocabulary used in the
other docs. Decisions are indexed in [decisions.md](decisions.md).

## What

A 3D-printer control stack: Rust firmware for microcontroller boards plus a
Rust host daemon on a small Linux machine. Feature baseline is Klipper/Kalico
(what a user can do), not their design or code; the work is clean-room
(`AGENTS.md`). Licence MPL-2.0.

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
 per-device link (USB / CAN / ...)        -- ordered datagrams, whole or lost
        |
 device firmware (Rust, Embassy)          -- step generation, pins, sensors
```

What is built and what runs where: [`docs/dev/12-status.md`](dev/12-status.md);
the host side in detail: [host-architecture.md](host-architecture.md);
A plugin is a program of its own that the daemon starts, written in Rust or
in any other language that speaks the daemon's protocol. Python extensions are designed, not built.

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
- **Host-internal**: command time (sequential; extensions will run here)
  and print time (dedicated Rust threads), split at the planner.

Cross-device sync target: 25 us, a placeholder, not measured.

## Glossary

| term | meaning |
|---|---|
| device | one microcontroller running Kiseki firmware, reached over one link |
| link | point-to-point transport that delivers each datagram whole and in order, or loses it and counts the loss; nothing is retransmitted (`kiseki_link::Link`) |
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
| board definition, board file | `<id>.board.kdl` file describing a board's MCU and pins ([board-definition.md](board-definition.md)); the user guide says *board file* |
| printer config | the KDL file describing one printer: its devices, motors, axes, heaters and probes ([config.md](config.md)) |
| saved data | `<printer>.saved-data.kdl` beside the printer config, written by calibrations and loaded after the config |
| device id | the name a printer config gives a board's link (`link ... id=`); built into the image, the host finds the board by it |
| daemon | `ks-printer serve`, the long-running process that owns a printer's devices and serves its clients |
| one-shot command | `ks-printer run`, `exec` or `check`: the daemon's core for one task, then exit |
| bring-up | the daemon's start of a session: find each device, compare build hashes, set up drivers, synchronise clocks |
| emergency stop | a fault raised on purpose by the user; latched on disk across restarts, cleared only by a `recover` sent after it |
| latched | of a fault: it stays in force, refusing motion and heating, until cleared |
| host-loss timeout | time without a command after which a device stops motion and releases its drivers (default 5 s) |
| build hash | 64-bit hash of what an image is for (chip, flash, bootloader, board, link) and of its options; compared at bring-up and flash |
| image id | hash of the bytes an image puts into flash; a flash succeeds only when the board reports it back |
| motor group | several steppers on one role that always receive the same steps |
| Katapult UUID | the 6-byte id Katapult derives from the chip's unique ID to name a board on CAN |
| chip-suffixed id | a device id that the firmware completes with four hex digits of its Katapult UUID, so identical boards share one image |
| BOOTSEL | the RP2040's ROM bootloader mode, a USB drive named `RPI-RP2` |
| release package | the archive a release ships: programs, configs, web pages and firmware source, no images |
| data directory | where Kiseki keeps run-time files: print files, per-printer state, saved firmware images |
| eddy travel guard | the eddy probe watching the bed during probing and homing travels; it stops a travel when the bed comes within the *guard height* |
| coarse steps | Z tilt's corrections of at most `max-correction` each, for a bed further off level than one round may correct |
| `constrained` | optional per-board flag for very small chips; what it disables is undefined |
| core feature | a built-in that cannot be expressed through the extension API |

# 1. Overview

Kiseki is a 3D-printer control stack in Rust: a host program on a small Linux
machine and firmware on the printer's microcontroller boards. The host does
everything that needs knowledge (G-code, kinematics, planning, temperature
maths); the boards execute timed actions and enforce the safety rules that
must not depend on the host. Klipper/Kalico is the feature baseline; the
design and the code are new.

This chapter gives the picture the other chapters fill in.

## What runs where

```mermaid
flowchart LR
    subgraph H["Host: Linux machine"]
        direction TB
        GC["G-code and jobs<br/>kiseki-gcode"]:::host
        MA["Machine: state, planner, queue<br/>kiseki-machine"]:::host
        HO["Client, clock model, relay hub<br/>kiseki-host"]:::host
        GC --> MA --> HO
    end
    HO -- "USB serial link" --> F1["Device: mainboard MCU<br/>fw-core + board code"]:::device
    HO -- "CAN link" --> F2["Device: toolhead MCU<br/>fw-core + board code"]:::device
```

* **Host.** One process, which owns its devices exclusively (a lock per
  device). It is either the device-level debug tool (`kiseki-device`
  against one device) or `kiseki-printer`, which runs a whole printer:
  as the host daemon serving a JSON API over a Unix socket and a
  WebSocket to the `kiseki-cli` client and the web pages, or as a one-shot
  command (`check`, `run`, `exec`) through the same core
  ([`docs/daemon-proposal.md`](../daemon-proposal.md),
  [`docs/binaries-proposal.md`](../binaries-proposal.md)). The host owns the
  printer configuration, parses G-code, plans motion, and sends every motor
  its own stream of short polynomial pieces called *segments*. It runs the
  heater controllers and sends duty cycles with deadlines.
* **Device.** One microcontroller running Kiseki firmware, reached over one
  point-to-point *link* (USB CDC-ACM serial or classic CAN). The firmware
  runs on STM32G0B1 and STM32H723 (`kiseki-fw-stm32`) and, as a probe-only
  device with no motors, on the RP2040 (`kiseki-fw-rp`). A printer can
  have several devices; the host talks to each directly. The firmware
  evaluates segments at a fixed rate, emits step pulses, switches heater and
  fan outputs, samples sensors, watches trigger inputs, and applies the
  device-side safety rules.
* **Shared code.** The device logic that does not touch hardware lives in
  `kiseki-fw-core`. The firmware and the simulator both run it, so most
  firmware behaviour is tested on a PC. The motion arithmetic lives in
  `kiseki-motion-eval` and is run by both the device and the host.

## Timing domains

There are three clocks to keep apart.

| domain | what it is | where defined |
|---|---|---|
| device tick | a free-running 32-bit counter on each device; 8 MHz (125 ns) on the STM32 boards, 1 MHz on the RP2040, 10 MHz in the simulator. Wraps; the host extends it. Every scheduled action on the wire is an absolute device tick | `Capabilities::tick_rate_hz`; STM32: `hal::TICK_HZ`, TIM2 |
| motion tick | the period at which the device evaluates one sample per motor: 10 kHz on the STM32G0 burst build (800 device ticks), 20 kHz on the H723 (400), 5 kHz on a G0 timed build (1600); the simulator follows the board (1000, 500, 2000 of its 10 MHz clock; 500 for the built-in device) | `Capabilities::motion_tick_ticks`; STM32: `motion::MOTION_HZ`, SysTick |
| print time | the host's time line for planned motion, in host seconds. Converted to each device's ticks through that device's clock model | `kiseki_host::clock::ClockModel`, `kiseki_machine::trajectory::SampleGrid` |

The host owns time. For every device it keeps a clock model (offset and
rate, fitted by least squares over `kiseki/clock` exchanges) and uses it in
both directions: to place a segment's start on the device's tick counter, and
to map a tick a device reports (a trigger, a sample) back to host time.
Devices never talk to each other; two devices act at the same instant only
because the host converted one host instant into two tick values.

Inside the host there is a second split, between the **command thread**
(reads G-code, calls `Machine` methods, may block) and the **motion thread**
(plans, generates segments, feeds the device queues). Chapter 9 covers it.

## Life of a move

One `G1` line, from text to step pulses. The names are real functions and
types; chapters 3, 4 and 5 expand each stage.

```mermaid
sequenceDiagram
    participant G as Interpreter
    participant M as Machine queue
    participant T as Motion thread
    participant C as Client and link
    participant L as Device: link context
    participant I as Device: motion interrupt
    G->>M: queue_move(target, speed)
    M->>T: pending move
    T->>T: lookahead, pieces, segments
    T->>C: kiseki/motion/enq (one per segment)
    C->>L: framed datagram
    L->>L: decode, validate at queue tail
    L->>I: push into the motor's ring
    L-->>C: EnqueueAck (free slots, completed)
    I->>I: every motion tick: evaluate, step
    I-->>C: Credit topic when slots free up
```

1. **Parse.** `kiseki_gcode::parse_line` turns the line into a
   `Command::Move`; `Interpreter::execute` applies the modal state (absolute
   or relative, feed rate, offsets) and calls `Machine::queue_move`.
2. **Queue.** The move goes into the machine's pending list and the call
   returns. The command thread blocks only when too much is pending.
3. **Plan.** The motion thread (`kiseki-machine/src/queue.rs`) keeps a window
   of moves that always ends at rest. `lookahead::plan` sets junction speeds;
   each move becomes constant-acceleration `Piece`s in print time.
4. **Segments.** For each device a `SampleGrid` maps print time onto that
   device's motion ticks. For each motor, `trajectory::MotorGen` turns pieces
   into order-2 segments whose samples lie on the ideal trajectory.
5. **Send.** Segments go out as `kiseki/motion/start`, `enq` and `end`
   requests, never more than the device has free queue slots (*credit*). The
   host keeps a *mirror* of each motor's evaluator, so it knows the device's
   position without asking.
6. **Receive.** On the device, the link context decodes the request,
   validates the segment against the position at the tail of the queue
   (`kiseki_motion_eval::prepare`) and pushes it into the motor's ring. The
   reply carries the free slots and the count of completed segments.
7. **Execute.** Every motion tick the motion interrupt advances each active
   motor's evaluator by one sample. The carry out of the fixed-point fraction
   is the number of whole microsteps to emit in this tick; the board code
   emits them as STEP pulses.
8. **Credit.** When enough slots have freed, the device sends a `Credit`
   topic and the host sends more.

A run of moves ends with a segment that carries the end flag and brings the
motor to rest. A queue that runs empty without that flag is a fault
(`QueueUnderrun`), because moves are synchronised across devices and one
device stopping silently would be unsafe.

## Safety split in one paragraph

A device never needs the host to become safe. Drivers start released and are
energised only on request. A heater runs only while it is configured,
commanded and inside a deadline of at most 3 s. When the link reports a
disconnect the device stops motion at once; when it has heard nothing from a
host for the host-loss timeout (5 s by default) it stops motion and releases
the drivers; only commands and the host's lifeline (`kiseki/host/alive`)
restart that timer, reads never do. Faults of severity `StopMotion` or higher latch and
turn the heaters off. Chapter 5 covers the firmware-level guards (overrun
guard, watchdog, panic path), chapter 7 the thermal rules.

## Glossary

| term | meaning |
|---|---|
| device | one microcontroller running Kiseki firmware, reached over one link |
| link | a point-to-point transport that carries whole datagrams in order (`kiseki_link::Link`) |
| datagram, message | one protocol message: a 3-byte header plus a postcard-encoded body |
| endpoint | a request with a reply (`kiseki/motion/enq`) |
| topic | a one-way message without a reply (`kiseki/fault`, `kiseki/heater/set`) |
| device tick | one count of the device's free-running counter |
| motion tick | the evaluator sample period, 10 or 20 kHz by chip (5 kHz on the G0's timed-step build) |
| daemon | `kiseki-printer`: the long-running host process with the JSON API, one command queue and one print job |
| build hash | the hash a firmware image reports at identify: board file, link and the image's firmware build options; the host refuses a mismatch |
| lifeline | `kiseki/host/alive`, the session's message that keeps a device's host-loss timer running |
| segment | one polynomial piece (order at most 3) of one motor's trajectory, `WireSegment` |
| stream | a run of segments on one motor, from a start segment to an end segment |
| credit | free slots in a motor's device queue; the host never sends more |
| mirror | the host's copy of a motor's evaluator state, bit-exact with the device (`kiseki_host::motion::Mirror`) |
| run | one stream per motor on every device, from rest to rest, started at one host instant |
| fault | a typed device error (`kiseki_proto::Fault`); `StopMotion` and above latch |
| halt | stop motion now and discard queues; does not clear a fault |
| lock-out | a fault that cannot be cleared until the device resets (`TickOverrun`, `BootCheck`, `InterruptPriority`, `InternalError`) |
| stop group | a set of motors that stop together when a trigger fires |
| M, H, L | the three cores of `kiseki-fw-core`: motion, housekeeping, link |
| chore | one housekeeping item run after the fast path of a motion tick |
| schema hash | a 64-bit hash of the whole protocol schema (`SCHEMA_HASH`); host and device must match |
| board file | `configs/boards/<id>.board.kdl`: a board's MCU, pins and resources |
| printer config | a KDL file describing one printer in terms of board resources |
| `cargo build-fw` | the firmware build tool (`kiseki-fwbuild`): builds, and with `--flash` flashes, an image from a printer config or a board file |
| bean | one work item in `.beans/` (the project's issue tracker) |

## Where to go next

* The crates and how they depend on each other: [chapter 2](02-repository-map.md).
* The older overview with goals and motivation:
  [`docs/overview.md`](../overview.md).

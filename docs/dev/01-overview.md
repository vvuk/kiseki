# 1. Overview

Kiseki is a 3D-printer control stack written in Rust. A host program runs
on a small Linux computer, and firmware runs on the printer's
microcontroller boards.

The host does everything that needs knowledge of the printer: G-code,
kinematics, motion planning and temperature control. The boards execute
timed actions and enforce the safety rules that must hold even when the
host fails.

This chapter gives the overall picture. The later chapters fill it in.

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

**The host** is one process, `kiseki-printer`. It owns the printer
configuration, parses G-code, plans motion and sends every motor its own
stream of short polynomial pieces called *segments*. It also runs the
heater controllers and sends duty cycles with deadlines. Clients reach it
through a JSON API on a Unix socket and a WebSocket: `kiseki-cli` and the
web pages. The same core also runs one-shot commands (`check`, `run`,
`exec`). A separate debug tool, `kiseki-device`, talks to a single device.

**A device** is one microcontroller running Kiseki firmware. The host
reaches it over one point-to-point *link*, either USB serial or classic
CAN. A printer can have several devices, and the host talks to each one
directly. The firmware evaluates segments at a fixed rate, emits step
pulses, switches heater and PWM outputs, samples sensors, watches trigger
inputs and applies the device-side safety rules. It runs on the STM32G0B1
and STM32H723 (`kiseki-fw-stm32`) and, as a probe-only device without
motors, on the RP2040 (`kiseki-fw-rp`).

**Shared code.** All device logic that does not touch hardware is in
`kiseki-fw-core`. The firmware and the simulator both run it, so most
firmware behaviour can be tested on a PC. The motion arithmetic is in
`kiseki-motion-eval`, which the device and the host both run.

## Timing domains

There are three notions of time.

| domain | what it is |
|---|---|
| device tick | A free-running 32-bit counter on each device: 8 MHz on the STM32 boards, 1 MHz on the RP2040, 10 MHz in the simulator. It wraps, and the host extends it. Every scheduled action on the wire is given as an absolute device tick. |
| motion tick | The period at which a device evaluates one sample per motor: 10 kHz on the STM32G0, 20 kHz on the H723. A device reports both rates in its `Capabilities`. |
| print time | The host's time line for planned motion, in seconds. |

The host owns time. For every device it keeps a *clock model*, an offset
and a rate fitted to repeated `kiseki/clock` exchanges
(`kiseki_host::clock::ClockModel`). It uses the model in both directions:
to place a segment's start on the device's tick counter, and to map a tick
that a device reports, such as a trigger, back to host time.

Devices never talk to each other. Two devices act at the same instant only
because the host converted one host instant into two tick values.

Inside the host, work is split between two threads. The **command thread**
reads G-code and calls `Machine` methods, and may block. The **motion
thread** plans, generates segments and feeds the device queues.
[Chapter 9](09-host.md) covers this.

## Life of a move

This section follows one `G1` line from text to step pulses. Chapters 3,
4 and 5 expand each stage.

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
(`QueueUnderrun`). Moves are synchronised across devices, so one device
stopping silently would be unsafe.

## The safety split

A device never needs the host in order to become safe:

* Drivers start released and are energised only on request.
* A heater runs only while it is configured, commanded and inside a
  deadline of at most 3 s.
* When the link reports a disconnect, the device stops motion at once.
* When the device has heard no command from a host for the host-loss
  timeout (5 s by default), it stops motion and releases the drivers. Only
  commands and the host's lifeline message restart that timer. Reads never
  do.
* A fault of severity `StopMotion` or higher latches and turns the heaters
  off.

[Chapter 5](05-firmware-architecture.md) covers the firmware-level guards
(overrun guard, watchdog, panic path) and
[chapter 7](07-thermal.md) the thermal rules.

## Glossary

| term | meaning |
|---|---|
| device | one microcontroller running Kiseki firmware, reached over one link |
| link | a point-to-point transport that carries whole datagrams in order (`kiseki_link::Link`) |
| datagram, message | one protocol message: a 3-byte header plus a postcard-encoded body |
| endpoint | a request with a reply (`kiseki/motion/enq`) |
| topic | a one-way message without a reply (`kiseki/fault`, `kiseki/heater/set`) |
| device tick | one count of the device's free-running counter |
| motion tick | the evaluator's sample period: 10 or 20 kHz, depending on the chip |
| daemon | `kiseki-printer` running as a long-lived process, with the JSON API, one command queue and one print job |
| build hash | a hash of the board file, link and build options of a firmware image; the image reports it and the host refuses a mismatch |
| lifeline | `kiseki/host/alive`, the session's message that keeps a device's host-loss timer running |
| segment | one polynomial piece (order at most 3) of one motor's trajectory, `WireSegment` |
| stream | a run of segments on one motor, from a start segment to an end segment |
| credit | free slots in a motor's device queue; the host never sends more |
| mirror | the host's copy of a motor's evaluator state, bit-exact with the device (`kiseki_host::motion::Mirror`) |
| run | one stream per motor on every device, from rest to rest, started at one host instant |
| fault | a typed device error (`kiseki_proto::Fault`); `StopMotion` and above latch |
| halt | stop motion now and discard queues; does not clear a fault |
| lock-out | a fault that cannot be cleared until the device resets (`TickOverrun`, `BootCheck`, `InterruptPriority`, `InternalError`, and the DMA step playback's `StepGateClosed`, `StepStreamStopped`, `StepRingOverflow`) |
| stop group | a set of motors that stop together when a trigger fires |
| M, H, L | the three cores of `kiseki-fw-core`: motion, housekeeping, link |
| chore | one housekeeping item run after the fast path of a motion tick |
| schema hash | a 64-bit hash of the whole protocol schema (`SCHEMA_HASH`); host and device must match |
| board file | `configs/boards/<id>.board.kdl`: a board's MCU, pins and resources |
| printer config | a KDL file describing one printer in terms of board resources |
| `cargo build-fw` | the firmware build tool (`kiseki-fwbuild`): builds, and with `--flash` flashes, an image from a printer config or a board file |
| bean | one work item in `.beans/` (the project's issue tracker) |

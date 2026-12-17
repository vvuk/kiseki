# 1. Overview

This chapter gives the whole system in outline: which program runs on
which computer, how the parts agree on time, what happens to one line of
G-code on its way to the motors, and which safety rules the firmware
keeps by itself. It assumes no earlier reading. The later chapters fill
in each part, and the glossary at the end defines the words they use.

## Two halves

Kiseki controls a 3D printer from two places. A *host* program runs on a
small Linux computer beside the printer. *Firmware* runs on each of the
printer's microcontroller boards.

The division follows one rule: anything that needs to know about the
printer happens on the host, and anything that must happen at an exact
instant happens on a board. The host reads the printer config, parses
G-code, computes kinematics, plans motion and runs the heater
controllers. The boards carry out timed actions that the host has
scheduled, and keep the safety rules that must hold even when the host
has failed.

This keeps the firmware small and the same on every printer. A board
does not know whether it drives a CoreXY or a bed slinger. It knows only
that motor 2 must follow a given polynomial from a given tick.

## What runs where

```mermaid
flowchart LR
    subgraph H["Host: Linux computer"]
        direction TB
        GC["G-code and jobs<br/>kiseki-gcode"]:::host
        MA["Machine: state, planner, queue<br/>kiseki-machine"]:::host
        HO["Client, clock model, relay hub<br/>kiseki-host"]:::host
        GC --> MA --> HO
    end
    HO -- "USB link" --> F1["Device: main board<br/>fw-core + board code"]:::device
    HO -- "CAN link" --> F2["Device: toolhead board<br/>fw-core + board code"]:::device
```

### The host

The host is one process, `ks-printer`, built from `kiseki-printer`. Run
as `ks-printer serve` it is the *daemon*: it owns the printer config and
the devices, keeps one command queue and runs one print job at a time.
It publishes a JSON API on a Unix socket and on a WebSocket. Every front
end is a separate program that talks to that API:

* `ks`, the command-line client (`kiseki-cli`);
* `ks-tui`, the full-screen terminal interface (`kiseki-tui`), which
  `ks tui` starts;
* the web front end in `web/`, which the daemon serves;
* `ks-moonraker` (`kiseki-moonraker`), which speaks a Moonraker-compatible
  API so that existing web front ends can drive a Kiseki printer.

The same binary also has one-shot modes that bring the printer up, do
one thing and exit: `check`, `run`, `exec`, `token` and `replay`.

Two tools work below the daemon. `ks-device` (`kiseki-device`) talks to
a single device directly, for debugging and bench work. `ks-fw`
(`kiseki-fwbuild`, run as `cargo fw`) builds firmware images and flashes
them.

### The devices

A *device* is one microcontroller running Kiseki firmware. The host
reaches each device over its own point-to-point *link*, either USB or
classic CAN. A printer can have several devices, and the host talks to
each one separately. Devices never talk to each other.

The firmware evaluates motion segments at a fixed rate and emits step
pulses. It also switches heater and PWM outputs, samples sensors,
watches trigger inputs, and applies the device-side safety rules. Two
firmware crates exist, in the separate workspace under `fw/`:

* `kiseki-fw-stm32` for the STM32G0B1, STM32H723, STM32H750 and
  STM32F103;
* `kiseki-fw-rp` for the RP2040, which runs as a probe-only device
  without motors (the BTT Eddy USB).

### Shared code

The device logic that does not touch hardware lives in
`kiseki-fw-core`. The firmware runs it on the chip, and the simulator
`kiseki-sim` runs the same code on a PC. This is why nearly all firmware
behaviour can be tested on a PC, and why every Kiseki feature can run end
to end on a simulated printer.

The motion arithmetic lives in `kiseki-motion-eval`. Host and device
both run it, and they must produce the same bits: the host predicts
every motor's position exactly by running the same integer evaluator as
the device ([chapter 4](04-motion.md)).

## Timing domains

Three kinds of time appear in the code, and every value of time belongs
to exactly one of them.

**Device ticks.** Each device has a free-running 32-bit counter. It
counts at 8 MHz on the STM32 boards, at 1 MHz on the RP2040 and at
10 MHz in the simulator. Every action the host schedules on a device is
given as an absolute tick of that counter. The counter wraps, about
every nine minutes at 8 MHz. The host extends it to 64 bits
(`kiseki_proto::extend_tick`), and compares two ticks by their wrapping
difference (`kiseki_proto::tick_diff`).

**Motion ticks.** A device evaluates one sample of every motor's
trajectory once per *motion tick*. The rate depends on the chip and the
step output it was built with:

| chip | step output | motion tick | device ticks per motion tick |
|---|---|---|---|
| STM32G0, STM32F103 | `burst` | 10 kHz | 800 |
| STM32G0 | `precise-interrupt`, `precise-ring` | 5 kHz | 1600 |
| STM32H7 | `burst`, `precise-dma` | 20 kHz | 400 |
| STM32H7 | `precise-ring` | 10 kHz | 800 |
| RP2040 | none | 10 kHz | 100 |
| simulator | any | 20 kHz by default | 500 |

The *step output* is the firmware's way of putting steps on the pins;
[chapter 6](06-step-output-and-drivers.md) describes the four. The rates
are `MOTION_HZ` in each firmware crate's `motion.rs`. A device reports
its tick rate and the length of its motion tick in device ticks in its
`Capabilities`, so the host never assumes either.

**Print time.** The host plans motion on its own time line, *print
time*, in seconds. The planner places every move in print time, and only
the last step of segment generation converts print time into each
device's ticks.

The host owns time. For each device it keeps a *clock model*, an offset
and a rate fitted to repeated clock exchanges with the device
(`kiseki_host::clock::ClockModel`,
[chapter 9](09-host.md#the-clock-model)). The model is used in both
directions. It places the start of a segment stream on the device's tick
counter, and it maps a tick that a device reports, such as the moment a
trigger fired, back to host time.

Because devices never talk to each other, two devices act at the same
instant only because the host converted one host instant into two tick
values, one for each device's clock model.

Inside the host, motion is split between two threads. The *command
thread* reads G-code and API requests and calls `Machine` methods; it
may block. In the daemon it is the thread `daemon-command`. The *motion
thread*, `machine-motion`, plans the queued moves, generates segments and
keeps the device queues fed. [Chapter 9](09-host.md) describes both,
with the other threads of the daemon.

## The life of a move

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
   `Command::Move`. `Interpreter::execute` applies the modal state, such
   as absolute or relative mode, the feed rate and the offsets, and calls
   `Machine::queue_move`.
2. **Queue.** The move goes into the machine's pending list and the call
   returns at once. The command thread blocks only when too many moves
   are pending.
3. **Plan.** The motion thread (`kiseki-machine/src/queue.rs`) keeps a
   window of moves that always ends at rest. `lookahead::plan` sets the
   speed at each junction, and each move becomes a few `Piece`s of
   constant acceleration in print time.
4. **Make segments.** For each device a `SampleGrid` maps print time
   onto that device's motion ticks. For each motor,
   `trajectory::MotorGen` turns the pieces into order-2 segments whose
   samples lie on the ideal trajectory.
5. **Send.** Segments go out as `kiseki/motion/start`, `kiseki/motion/enq`
   and `kiseki/motion/end` requests. The host never sends more than the
   device has free queue slots; this allowance is called *credit*. The
   host keeps a *mirror* of each motor's evaluator, so it knows the
   device's position without asking for it.
6. **Receive.** On the device, the link context decodes the request. It
   checks the segment against the position the motor will have at the
   tail of its queue (`kiseki_motion_eval::prepare`) and pushes it into
   the motor's ring. The reply carries the number of free slots and the
   count of completed segments.
7. **Execute.** On every motion tick the motion interrupt advances each
   active motor's evaluator by one sample. The carry out of the
   fixed-point fraction is the number of whole microsteps the motor
   moves in this tick, and the board code emits them as STEP pulses.
8. **Credit.** When enough slots have come free, the device sends a
   `Credit` topic and the host sends more segments.

A run of moves ends with a segment that carries the end flag and brings
each motor to rest. A queue that runs empty without that flag is a fault,
`QueueUnderrun`. Moves on different devices are synchronised, so a
device that ran dry and stopped quietly would leave the others moving
alone; the fault makes every device stop.

## The safety split

A device never needs the host in order to become safe. These rules are
enforced in the firmware alone:

* Stepper drivers start released, and are energised only on request.
* A heater drives only while it is configured, and only until the
  deadline of its last command, which is at most 3 s away
  (`HEATER_MAX_HOLD_MS`). A host that stops sending turns its heaters
  off.
* When the link reports a disconnect, such as a closed USB port, the
  device stops motion and turns every heater off at once.
* When the device has heard no command for the *host-loss timeout*,
  5 s by default, it stops motion, turns every heater off and releases
  the drivers. Only commands and the host's *lifeline* restart that
  timer; reads never do.
* A fault of severity `StopMotion` or higher latches, stops all motion
  and turns the heaters off. A `Shutdown` fault also releases the
  drivers.

[Chapter 3](03-wire-protocol.md) describes the faults and the host-loss
timer, [chapter 5](05-firmware-architecture.md) the firmware's own
guards (the overrun guard, the watchdog, the panic path) and
[chapter 7](07-thermal.md) the thermal rules.

## Glossary

The project's glossary is in [`docs/overview.md`](../overview.md). The
terms below are the ones this guide relies on.

| term | meaning |
|---|---|
| board file | `configs/boards/<id>.board.kdl`: a board's MCU, pins and resources |
| bring-up | the machine's path from opening the links to `Ready`: connect, configure, enable ([chapter 9](09-host.md)) |
| build hash | a hash of the board file, the link and the build options of a firmware image; the image reports it and the host refuses a mismatch with the printer config |
| chore | one housekeeping item, run after the fast path of a motion tick |
| clock model | the host's offset and rate for one device's tick counter, fitted to clock exchanges (`ClockModel`) |
| command thread | the host thread that runs G-code and API commands and may block; in the daemon, `daemon-command` |
| credit | free slots in a motor's device queue; the host never sends more segments than that |
| daemon | `ks-printer serve`: the long-lived host process, with the JSON API, one command queue and one print job |
| datagram | one protocol message on a link: a header of 3 bytes or more and a postcard-encoded body |
| device | one microcontroller running Kiseki firmware, reached over one link |
| device tick | one count of a device's free-running counter (`Capabilities::tick_rate_hz`) |
| endpoint | a request that gets a reply, such as `kiseki/motion/enq` |
| fault | a typed device error (`kiseki_proto::Fault`); `StopMotion` and above latch |
| halt | stop motion now and discard the queues; it does not clear a fault |
| lifeline | `kiseki/host/alive`, a clock exchange that counts as a command, so it restarts a device's host-loss timer; a host session takes its clock samples with it |
| link | a point-to-point transport that delivers whole datagrams in order or not at all (`kiseki_link::Link`) |
| lock-out | a fault that only a device reset clears ([chapter 3](03-wire-protocol.md) lists them) |
| M, H, L | the three cores of `kiseki-fw-core`: motion, housekeeping and link |
| mirror | the host's copy of a motor's evaluator state, bit-exact with the device's (`kiseki_host::motion::Mirror`) |
| motion thread | the host thread that plans queued moves and streams their segments, `machine-motion` |
| motion tick | the period at which a device evaluates one sample per motor (`Capabilities::motion_tick_ticks` device ticks); 5 to 20 kHz by chip and step output |
| motor group | motors that always take identical steps, streamed as one leader with followers (`precise-ring` images only) |
| print time | the host's planning time line, in seconds; converted to each device's ticks through its clock model |
| printer config | a KDL file describing one printer in terms of its boards' resources |
| run | one stream per motor on every device, from rest to rest, started at one host instant |
| schema hash | a 64-bit FNV-1a hash of the whole protocol schema (`SCHEMA_HASH`); host and device must match |
| segment | one polynomial piece, of order at most 3, of one motor's trajectory (`WireSegment`) |
| step limit | the most steps one motor may take in one motion tick (`Capabilities::max_steps_per_tick`) |
| step output | how an image puts steps on the pins: `burst`, `precise-interrupt`, `precise-ring` or `precise-dma` ([chapter 6](06-step-output-and-drivers.md)) |
| stop group | a set of motors that stop together when a trigger fires |
| stream | the segments of one motor from a start segment to an end segment |
| topic | a one-way message without a reply, such as `kiseki/fault` or `kiseki/heater/set` |
| triggered stop | a move that ends early, on the device, when a sensor condition becomes true; not a fault ([chapter 8](08-triggered-stops.md)) |

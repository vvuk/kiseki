# 12. Kiseki compared with Klipper

This chapter is for readers who know Klipper (or Kalico) and want to know
how Kiseki differs underneath.

Kiseki is written without reading Klipper's source or documentation. What
this chapter says about Klipper is general knowledge and should be read as
a summary; check Klipper's own documentation where a detail matters. The
Kiseki side is described in detail in the
[developer guide](../dev/README.md).

## Design

Both systems split the work the same way: a Linux host reads G-code and
does kinematics and planning, the boards execute timed actions, several
boards make one printer, and the host keeps a model of every board's
clock. The differences start with what crosses the wire.

### Motion on the wire

| | Klipper | Kiseki |
|---|---|---|
| what the host sends | step times: for each stepper, compressed runs of steps (a first interval, a count, a change per step) | trajectories: for each motor, a stream of polynomial segments of order up to 3, in fixed point, sampled once per motion tick |
| what the board computes | when the next step is due, from the run | the motor's position at every motion tick (three additions per sample); the whole microsteps that fall out are the steps |
| when a step happens | at its own scheduled time, by a timer | within its motion tick (100 µs on an STM32G0, 50 µs on the H723), as a burst at the start of the tick; steps placed inside the tick are a build option, not the default |
| who knows the position | the host, from the steps it generated | both: host and board run the same integer arithmetic, so the host's mirror of each motor equals the board's position bit for bit. The host compares them during and after every run and faults on a difference |
| position on the wire | implied by the steps | never sent; each segment continues from where the last one ended |
| flow control | the host budgets the board's queue | credit: every reply carries the free slots of that motor's queue, and the host never sends more |
| a board that runs dry | a scheduling error on the board, which shuts down | the planned path always ends at rest, so a stream ends cleanly when input stops; an empty queue without an end segment is a fault |

One consequence of the segment format: the segment generator relies on
motor positions being linear in the pose, which holds for cartesian and
CoreXY. Klipper solves for each step's time and so handles non-linear
kinematics (delta) with the same machinery.

### Protocol

| | Klipper | Kiseki |
|---|---|---|
| schema | a command dictionary generated when the firmware is built and stored in it; the host downloads it and adapts | the Rust types of one crate (`kiseki-proto`), encoded with `postcard`; a hash over every endpoint, key and type is compiled into host and firmware |
| a mismatch | the host works with the board's dictionary where it can, and asks for a reflash where it cannot | only `identify` is frozen. Any other difference in the schema hash refuses the connection. The image's build hash also covers its board file and options, and the host refuses an image built with other options than the printer config asks for |
| lost data | the serial layer numbers its blocks and retransmits | no retransmission in the link layer. USB frames carry a CRC and CAN messages a counter; a loss is detected, counted and left to the protocol, where a gap in a motor's segment sequence is a fault |
| CAN | the serial byte stream carried in CAN frames | the same datagrams split into classic 8-byte frames; node ids assigned by discovery at every start |
| heater and fan commands | scheduled pin changes | one-way messages that each carry a deadline; the answer is the applied duty in the next thermal report |

### Errors

| | Klipper | Kiseki |
|---|---|---|
| a board-side error | the board enters shutdown; the host needs `FIRMWARE_RESTART` | a typed fault with a severity. `StopMotion` stops all motion, turns heaters off and latches; the host clears it without resetting the board. Four lock-out faults hold until reset, with the link still up |
| a host that goes quiet | the board shuts down | every heater command expires after 2 s; the host-loss timer (5 s by default, restarted by commands and never by reads) then stops motion and releases the drivers. An unplugged USB cable stops motion at once and keeps the drivers enabled until that timer |
| an emergency stop | `M112`: shutdown | a latch in the daemon that is kept on disk, survives a restart and is cleared only by a `recover` sent after it |
| an unknown G-code command | reported, and the print goes on | a policy; by default only a short list of harmless commands is skipped and anything else stops the job |
| a config mistake | reported when the host starts | unknown nodes and properties are errors with line, column and a suggestion; `check` validates a config against its board files without opening a device |

### Heat

In both the host turns readings into temperatures and runs the control
loop. They differ in how much the board enforces alone.

| | Klipper | Kiseki |
|---|---|---|
| board-side checks | the sensor reading inside its allowed range | all in raw ADC units, with limits the host computed from the sensor model: hot limit, plausible range, jump between reports, stuck reading, stale conversion, and heating without the reading rising |
| host-side checks | `verify_heater` | a monitor in degrees: not heating, temperature lost, falling while heating, stuck on, divergence from the model |
| changing limits | by the config at start | a heating heater takes only a no-weaker config; an off heater takes any new one |
| after a fault | restart | every heater is off and disarmed until configured again, so a stale command after a clear does nothing |
| hot-end fan | a host rule | a rule the board enforces itself while the sensor reads above the threshold |
| watchdog | the board's | an image without the hardware watchdog refuses to configure a heater |

### Homing across boards

Both stop motors on one board from a sensor on another through the host,
with a keep-alive so a silent sensor board also stops the move. Kiseki
names the pieces: a stop group (motors on any devices plus one trigger)
and a relay in the host. The reference is the sensor board's tick at the
trigger; the host converts it through the two clock models and reads each
motor's position at that tick from its bit-exact mirror, so the stop
latency does not move the reference and the board keeps no step history.

### Firmware, pins and configuration

| | Klipper | Kiseki |
|---|---|---|
| a firmware image | generic for a chip (`make menuconfig`); the host assigns every pin at start | built for one board from its board file (pins, drivers, outputs), with the device id and options of the printer config baked in: `cargo fw build --config printer.kdl --device main` |
| pins in the config | chip pins (`PB13`, `!PC2`, `^PA5`) | board names (`main:X`, `main:HE0`); the chip pins, polarities and pull-ups are in `configs/boards/<id>.board.kdl`, shared by the firmware build and the host |
| config format | `printer.cfg`, sections of `key: value` | KDL, with `include`: an including file gives only the values it changes (nodes merged) and can `remove` any node |
| calibration results | `SAVE_CONFIG` rewrites `printer.cfg` | saved at once in `<printer>.saved-data.kdl` beside the config, loaded after it; each result records what it was made with and is skipped when that changes. Only the eddy probe calibration so far; the heater fit still prints a block to paste |
| flashing | per-board procedures, or Katapult's flashtool | `cargo fw flash ...`, with its own clients for Katapult (USB and CAN) and the RP2040 ROM, or a debug probe; it refuses a board that is moving or heating and succeeds only when the board answers with this build's hash |

### Host structure and API

| | Klipper | Kiseki |
|---|---|---|
| host process | a Python event loop with C code for step generation | Rust; a command thread and a motion thread split at the planner, with the daemon's intake, files and publisher threads around them |
| API | Klipper's socket; Moonraker in front of it for web front ends | a typed JSON API in the daemon itself (Unix socket and WebSocket); every method is classed as queued, immediate or read, and G-code is one client of the same calls. `ks-moonraker` serves Moonraker's API in front of it for the Klipper front ends ([chapter 13](13-moonraker-shim.md)) |
| macros and extensions | G-code macros with templates; Python modules loaded into the host | G-code macros defined in the config, with typed parameters and expressions. Extensions are not built; they are designed as clients of the API, not code inside the host |
| one board, two programs | whoever opens the port | an exclusive lock per board, taken before any open |

## Implementation

| | Klipper | Kiseki |
|---|---|---|
| languages | Python and C on the host, C on the boards | Rust on both |
| firmware runtime | its own scheduler of timers and tasks | Embassy for the chip and its peripherals; the motion tick is an interrupt above everything else |
| device logic | compiled per chip | one chip-independent crate (`kiseki-fw-core`: `no_std`, no heap, no panic on any input) that the firmware and the simulator both run; the chip crates only bring up hardware |
| sharing between interrupt and main code | interrupts masked around shared state | three cores (motion, housekeeping, link) that own their state and exchange it through single-producer rings and single-writer atomic words; plain loads and stores only, since the Cortex-M0+ has no compare-and-swap |
| `unsafe` | C throughout | denied per crate, allowed on single items with a written soundness argument and a record in `docs/decisions.md` |
| arithmetic in the step path | per-step interval updates | 64-bit additions on a fraction of 55 bits; segment validation, the only wide arithmetic, runs once at enqueue outside the interrupt |
| time on the host | the system clock | every timer, sleep and wait goes through one clock abstraction that is either real or virtual |
| licence | GPL-3.0 | MPL-2.0 |

## Algorithms

| | Klipper | Kiseki |
|---|---|---|
| lookahead | junction speed from a corner deviation set by `square_corner_velocity`; trapezoids | the same family: junction speed of an arc tangent to both moves at a fixed deviation derived from `square-corner-velocity`, a backward and a forward pass, one trapezoid per move. Each motor's device step limit is one of the move's limits |
| from trapezoid to motor | an iterative solver finds each step's time; step compression fits runs of steps | within a piece of constant acceleration a motor's positions at the device's sample times are exactly a quadratic, so one order-2 segment per piece reproduces it up to wire rounding; each segment is anchored on the ideal position of its last sample, so no error accumulates |
| data rate | compression of step runs | adjacent pieces merge while one quadratic, or else one cubic, stays within a tolerance of all of them (0.1 microstep, 0.25 on CAN) |
| keeping a board fed | the host buffers ahead in time | a re-plannable window of up to 2 s, moves committed 250 ms ahead, and where a board's queue could not hold 100 ms of motion at the current segment density the path speed is lowered |
| input shaping | the shaper's impulses applied in step generation; `zv`, `mzv`, `zvd`, `ei` and the hump variants | a transform between planner and segment generator: a sum of time-shifted copies of a piecewise quadratic is piecewise quadratic, so shaped motion is exact in the same wire format. `zv`, `mzv`, `zvd` |
| pressure advance | extruder position plus `K` times its velocity, smoothed over a time window | the same linear model written as three impulses on E (the speed averaged over a centred window), computed on the shaper's delayed time base so extrusion stays in step with shaped X/Y |
| clock model | a linear fit of board clock against host time | least squares over the lower-latency half of the last 64 exchanges, with an uncertainty bound; homing and moves are refused while it is above the device's limit |
| heater control | PID (`PID_CALIBRATE`) or watermark | bang-bang, or a first-order model with dead time fitted to a recorded step response |
| bed mesh | Lagrange or bicubic interpolation | bilinear, with bounded subdivision of long moves and a fade height; an adaptive run measures the print area from the file's extruding moves (not from object labels) at the configured spacing |

## Testing

Kiseki's device logic is one chip-independent crate. The firmware and the
simulator both run it, so the logic that controls a board is tested
without a board:

* End-to-end tests run a whole printer from a real config on the
  simulator, in virtual time and with injected clock drift, delay and
  jitter. The results are deterministic.
* The motion evaluator is checked with property tests against the
  host's closed-form computation.
* The firmware's concurrent parts are run under adversarial schedules,
  and Miri checks every module that contains `unsafe` code.
* The build fails if the motion tick's code grows past its bound or an
  image exceeds its share of the flash.
* A claim that needs real hardware is a recorded hardware test;
  [Hardware status](11-hardware-status.md) summarises them.

The developer guide's
[Simulator and tests](../dev/10-simulator-and-tests.md) chapter has the
details.

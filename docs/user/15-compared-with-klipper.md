# 15. Kiseki compared with Klipper

This chapter is for readers who know Klipper or Kalico and want to know
how Kiseki differs underneath. It compares design, not features; for
what Kiseki can do today, see [Hardware status](14-hardware-status.md),
and to move a printer over, see
[Migrating from Klipper](20-migrating-from-klipper.md).

Kiseki is written without reading Klipper's code or documentation. What
this chapter says about Klipper is general knowledge, kept broad on
purpose. Where a detail matters to you, check it in Klipper's own
documentation. The Kiseki side is described in full in the
[developer guide](../dev/README.md).

Both systems divide the work the same way. A Linux host reads G-code and
does the kinematics and the planning. The boards carry out timed
actions. Several boards can make up one printer, and the host keeps a
model of each board's clock. The differences start with what crosses the
wire.

## Motion on the wire

| | Klipper | Kiseki |
|---|---|---|
| what the host sends | step times, compressed | per motor, a stream of polynomial *segments* of order up to 3, in fixed point |
| what the board computes | when the next step is due | the motor's position at every *motion tick*, with three additions; each whole microstep passed is a step |
| when a step happens | at its own scheduled time | within its motion tick (100 µs on an STM32G0, 50 µs on an H723), by default at the tick's start; steps placed inside the tick are a build option |
| who knows the position | the host | both: host and board run the same integer arithmetic, so the host's copy equals the board's exactly. The host compares them during and after every move and faults on a difference. The position itself is never sent. |
| flow control | the host tracks the board's queue | *credit*: every reply gives the free places in the motor's queue, and the host never sends more |
| a board that runs out | an error that stops the printer | a planned path always ends at rest, so a stream that stops arriving ends cleanly; an empty queue without that end is a fault |

The segment generator relies on each motor's position being linear in
the toolhead position. This holds for cartesian and CoreXY, not for a
delta. Klipper, which solves for each step's time, does not need it.

## Protocol

| | Klipper | Kiseki |
|---|---|---|
| definition | the firmware describes its commands, and the host reads that at connect | host and firmware are built from the same Rust types; a *schema hash* over every message, field and type is compiled into both |
| a mismatch | the host adapts to the board | only `identify` is fixed across versions; any other schema difference refuses the connection. The host also refuses an image built with other options than the printer config asks for. |
| lost data | the link layer retransmits | no retransmission. USB frames carry a checksum and CAN messages a counter, so a loss is detected and counted; a gap in a motor's segments is a fault. |
| CAN | the serial byte stream in CAN frames | the same messages in classic 8-byte frames, node ids assigned by discovery at every start |
| heater and fan commands | scheduled pin changes | messages with a deadline; the board reports the duty applied in its next thermal report |

## Errors

| | Klipper | Kiseki |
|---|---|---|
| a board-side error | the board shuts down until a firmware restart | a typed *fault*. `StopMotion` and above stop motion, turn heaters off and latch; the host clears them without a reset. Four lock-out faults hold until reset, with the link up. |
| a host that goes quiet | the board shuts down | heater commands expire after 2 s; after the host-loss timeout (5 s by default, restarted by commands, never by reads) motion stops and drivers are released. An unplugged USB cable stops motion at once and releases the drivers at the timeout. |
| an emergency stop | `M112` shuts down | a latch in the daemon, kept on disk across restarts, cleared only by a `recover` sent after it |
| a config mistake | reported at start | errors with line, column and a suggestion; `ks-printer check` validates a config against its board files without opening a device |

An unknown G-code command stops a Kiseki print unless it is on a short
list of harmless ones
([Supported G-code](11-supported-gcode.md#everything-else-the-unknown-command-policy)).

## Heat

Both hosts turn readings into temperatures and run the control loop.
They differ in how much the board enforces alone
([Safety and limits](02-safety-and-limits.md)).

| | Klipper | Kiseki |
|---|---|---|
| checks on the board | the reading within its range | in raw ADC units, with limits the host computed from the sensor curve: hot limit, plausible range, jump between reports, stuck reading, stale conversion, heating without the reading rising |
| checks on the host | that a heater heats as expected | a monitor in degrees: not heating, temperature lost, falling while heating, stuck on, divergence from the model |
| changing limits | from the config at start | a heating heater accepts only limits at least as strict; an off one accepts any |
| after a fault | a restart | every heater is off and disarmed until configured again, so a stale command after a clear does nothing |
| hot-end fan | a host rule | a rule the board enforces itself above the threshold |
| watchdog | the board's | an image without the hardware watchdog refuses to configure a heater |

## Homing across boards

Both stop motors on one board from a sensor on another through the host,
with a keep-alive so that a silent sensor board also stops the move. In
Kiseki the reference is the sensor board's tick at the trigger. The host
converts it through both boards' clock models and reads each motor's
position at that instant from its exact copy, so the stop's delay does
not move the reference and the board keeps no step history.

## Firmware, pins and configuration

| | Klipper | Kiseki |
|---|---|---|
| firmware image | built for a chip, with options from a menu; the host assigns pins at start | built for one board from its *board file*, with the printer config's device id and options: `ks-fw build --config printer.kdl --device main` |
| pins in the config | the chip's pin names | the board's names (`main:X`, `main:HE0`); chip pins, polarities and pull-ups live in `configs/boards/<id>.board.kdl`, shared by firmware and host |
| config format | `printer.cfg`, sections of `key: value` | KDL with `include`; an including file gives only what it changes and can `remove` any node |
| calibration results | written back into the config by a save command | saved at once to `<printer>.saved-data.kdl`, loaded after the config; each result records what it was made with and is skipped when that changes. The eddy probe calibration is saved this way; the heater fit prints a block to paste. |
| flashing | per-board procedures, or Katapult's tool | `ks-fw flash`, with its own clients for Katapult (USB, CAN), the RP2040 ROM and a debug probe. It refuses a board whose motors are moving or enabled, and succeeds only when the board answers with the new build hash. |

## Host and API

| | Klipper | Kiseki |
|---|---|---|
| host process | Python, with C for step generation | Rust; commands and motion on separate threads, split at the planner |
| API | the host's socket, with Moonraker in front for web front ends | a typed JSON API in the daemon (Unix socket, WebSocket); each method is queued, immediate or a read, and G-code is one client of the same calls. `ks-moonraker` serves a Moonraker-compatible API in front of it ([Fluidd and Mainsail](16-moonraker-shim.md)). |
| macros, extensions | macros with templates; Python modules in the host | macros with typed parameters and expressions ([Macros](12-macros.md)); plugins are programs of their own that the daemon starts ([Plugins](03i-other-settings.md#plugins)); Python plugins do not run yet |
| languages, licence | Python and C; GPL-3.0 | Rust on host and board; MPL-2.0 |

## Implementation

| subject | Kiseki |
|---|---|
| firmware runtime | Embassy for the chip and peripherals; the motion tick is an interrupt above everything else |
| board logic | one chip-independent library, run by both the firmware and the simulator: no heap, no panic on any input. The chip code only brings up hardware. |
| shared state | three parts (motion, housekeeping, link), each owning its state, exchanging data through single-producer rings and single-writer words with plain loads and stores, since the Cortex-M0+ has no compare-and-swap |
| `unsafe` | denied per crate; allowed on single items with a written soundness argument, recorded in `docs/decisions.md` |
| step arithmetic | 64-bit additions on a 55-bit fraction; segment checks, the only wide arithmetic, run once at enqueue, outside the interrupt |
| one board, two programs | an exclusive lock per board, taken before it is opened |
| time on the host | every timer, sleep and wait goes through one clock, real or virtual, so a whole printer runs on the simulator in virtual time |

## Algorithms

| | Klipper | Kiseki |
|---|---|---|
| lookahead | junction speed from a corner deviation set by `square_corner_velocity`; trapezoids | the same family: the junction speed of an arc tangent to both moves at a deviation derived from `square-corner-velocity`, a backward and a forward pass, one trapezoid per move. Each motor's step limit is one of the move's limits. |
| trapezoid to motor | each step's time, then compression | within constant acceleration, a motor's positions at the board's sample times are exactly a quadratic, so one order-2 segment per piece reproduces it up to wire rounding; each segment is anchored on the ideal position of its last sample, so errors do not accumulate |
| data rate | compressed steps | adjacent pieces merge while one quadratic, else one cubic, stays within 0.1 microstep (0.25 on CAN) |
| keeping a board fed | scheduling ahead in time | a re-plannable window of up to 2 s, moves committed 250 ms ahead; where a queue could not hold 100 ms of motion at the current segment density, the path speed is lowered |
| input shaping | in step generation; several shaper types | a transform between planner and segment generator: time-shifted copies of a piecewise quadratic sum to a piecewise quadratic, so shaped motion is exact in the same format. `zv`, `mzv`, `zvd`. |
| pressure advance | position plus `K` times velocity, smoothed over a window | the same linear model as three impulses on E, on the shaper's delayed time base so extrusion stays in step with shaped X and Y |
| clock model | a linear fit of board clock against host time | least squares over the faster half of the last 64 exchanges, with an uncertainty bound; homing and moves are refused while it exceeds the board's limit |
| heater control | PID, or on/off | on/off, PID, or a first-order model with dead time fitted to a recorded step response |
| bed mesh | interpolation between probed points | bilinear, with long moves subdivided and a fade height; an adaptive run probes the area the file's extruding moves cover |

## Testing

Because the board's logic is one library that the simulator also runs,
most of it is tested without a board:

* End-to-end tests run a whole printer from a real config on the
  simulator, in virtual time, with clock drift, link delay and jitter
  added. The results are repeatable.
* The board's motion arithmetic is checked with property tests against
  the host's exact computation.
* The board's concurrent parts run under adversarial schedules, and Miri
  checks every module that contains `unsafe` code.
* The build fails if the motion tick's code grows past its limit or an
  image outgrows its share of the flash.
* A claim that needs real hardware is recorded as a hardware test;
  [Hardware status](14-hardware-status.md) summarises them.

The developer guide's
[Simulator and tests](../dev/10-simulator-and-tests.md) chapter has the
details.

# Kiseki developer guide

A guide to the internals of Kiseki as they are on `main`: how the code is
structured, where the important pieces are and how data flows. It is written
for someone who directs the work and reviews designs but has not read most of
the code. It does not restate every detail; each chapter links to the detailed
document for its subject.

Everything here was checked against the code when it was written. Where this
guide and the code disagree, the code is right. Decisions and their reasons
are in [`docs/decisions.md`](../decisions.md).

Code is cited as a path plus the name of a function, type or constant, never
a line number.

## Chapters

| # | chapter | what it covers |
|---|---|---|
| 1 | [Overview](01-overview.md) | what runs where, the timing domains, the life of a move, glossary |
| 2 | [Repository map](02-repository-map.md) | crates and their dependencies, the firmware workspace, where to start reading |
| 3 | [Wire protocol](03-wire-protocol.md) | header, endpoints and topics, schema hash, framing on USB and CAN, streams, credit, transmit queue, faults |
| 4 | [Motion](04-motion.md) | segments and the fixed-point evaluator, bit-exactness, the host planner, the device queue |
| 5 | [Firmware architecture](05-firmware-architecture.md) | the STM32 and RP2040 crates, execution contexts, shared state, priorities, the tick, guards and lock-outs, boot, logging, every `unsafe` |
| 6 | [Step output and drivers](06-step-output-and-drivers.md) | burst and timed step output, pulse rules, TMC2209 over UART, enable handling |
| 7 | [Thermal](07-thermal.md) | sensors, controllers, device-side safety, the hazard argument in brief, bound fans, PWM outputs (hardware or software PWM), LEDs |
| 8 | [Triggered stops, homing and probing](08-triggered-stops.md) | stop groups, the trigger tick, the relay, homing, Z tilt, bed mesh, the eddy probe path |
| 9 | [Host](09-host.md) | host layers, machine state machine, device ownership and liveness, print-time queue, clock model, jobs, telemetry, the daemon with its one-shot modes and client, virtual time |
| 10 | [Simulator and tests](10-simulator-and-tests.md) | `kiseki-sim`, virtual-time tests, schedule tests, Miri, the bench image, the tick-code guard, everyday checks and the landing gate |
| 11 | [Build system](11-build-system.md) | firmware `build.rs`, options, size budget, profiles, adding a board or chip, `cargo build-fw` and `--flash` |
| 12 | [Where things stand](12-status.md) | what has run on hardware, what only on the simulator, known open problems |

## Reading order

Chapters 1 and 2 first. After that the chapters stand alone; 3, 4 and 5 are
the core of the system and the others refer back to them.

## HTML version

The Markdown files are the source. A static HTML site with rendered diagrams
can be built from them (Node 22, no network needed after the first
`npm ci`):

```sh
docs/build-html.sh          # writes docs/_site/, open docs/_site/index.html
```

See [`docs/tools/README.md`](../tools/README.md).

## Conventions in the diagrams

Diagrams are Mermaid. Three kinds of box recur: **host** (code that runs on
the Linux machine), **device** (code that runs on a microcontroller) and
**wire** (links and messages between them). In the firmware chapter the
boxes are execution contexts instead: the motion interrupt, the peripheral
interrupts and thread mode. The HTML version colours these kinds and shows a
key under each diagram; a plain Markdown viewer shows the boxes uncoloured,
and the labels say which is which.

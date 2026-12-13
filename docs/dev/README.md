# Kiseki developer guide

This guide explains how Kiseki works inside: how the code is structured,
where the important pieces are, and how data flows between them. It does
not repeat every detail. Each chapter links to the reference document for
its subject.

If this guide and the code disagree, the code is right. Code is cited as a
path and the name of a function, type or constant, never as a line number.
Decisions and their reasons are in
[`docs/decisions.md`](../decisions.md).

To use Kiseki rather than work on it, read the
[user guide](../user/README.md).

## Chapters

Read chapters 1 and 2 first. After that the chapters stand alone.
Chapters 3, 4 and 5 are the core of the system, and the others refer back
to them.

| # | chapter | what it covers |
|---|---|---|
| 1 | [Overview](01-overview.md) | what runs where, the timing domains, the life of a move, glossary |
| 2 | [Repository map](02-repository-map.md) | the crates and their dependencies, where to start reading |
| 3 | [Wire protocol](03-wire-protocol.md) | messages, the schema hash, framing on USB and CAN, streams and credit, faults |
| 4 | [Motion](04-motion.md) | segments and the fixed-point evaluator, bit-exactness, the host planner, the device queue |
| 5 | [Firmware architecture](05-firmware-architecture.md) | execution contexts, shared state, the motion tick, guards and lock-outs, boot, every `unsafe` |
| 6 | [Step output and drivers](06-step-output-and-drivers.md) | step pulses, the step limit, enabling drivers, TMC2209 configuration |
| 6a | [DMA step output on the STM32H7](06a-dma-step-output.md) | `precise-dma`: the rings of BSRR words, the TIM5 pacer and TIM8 dead-man gate, what the motion tick writes, stops and exact counts |
| 7 | [Thermal](07-thermal.md) | sensors, controllers, device-side safety, fans, PWM outputs, LEDs |
| 8 | [Triggered stops, homing and probing](08-triggered-stops.md) | stop groups, the host relay, homing, the eddy probe |
| 9 | [Host](09-host.md) | the layers, the machine's states, the print-time queue, the clock model, print jobs, the daemon, virtual time |
| 10 | [Simulator and tests](10-simulator-and-tests.md) | the simulator, virtual-time tests, Miri, the bench image, how to run each check |
| 11 | [Build system](11-build-system.md) | how a board file becomes a firmware image, build options, adding a board or chip, the build and flash tool |
| 12 | [Where things stand](12-status.md) | what has run on hardware, what only on the simulator, known problems |

## Diagrams

The diagrams are Mermaid. Three kinds of box recur: **host** (code on the
Linux computer), **device** (code on a microcontroller) and **wire** (links
and messages between them). In the firmware chapter the boxes are
execution contexts instead. The HTML version colours the kinds and shows a
key under each diagram.

## HTML version

```sh
docs/build-html.sh          # writes docs/_site/; open docs/_site/index.html
```

See [`docs/tools/README.md`](../tools/README.md).

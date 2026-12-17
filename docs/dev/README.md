# Kiseki developer guide

This guide explains how Kiseki works inside, for someone about to change
the code. It describes how the system is put together and why it was
built that way. Each chapter links to the reference document that gives
the full facts of its subject.

If this guide and the code disagree, the code is right. Code is cited as
a path and the name of a function, type or constant, never as a line
number. The decisions that constrain the design, and their reasons, are
in [`docs/decisions.md`](../decisions.md).

To use Kiseki rather than change it, read the
[user guide](../user/README.md).

## Chapters

Read chapters 1 and 2 first. The other chapters stand alone, but
chapters 3, 4 and 5 describe the core of the system and the rest refer
back to them.

| # | chapter | what it covers |
|---|---|---|
| 1 | [Overview](01-overview.md) | what runs where, the timing domains, the life of a move, the safety split, glossary |
| 2 | [Repository map](02-repository-map.md) | the crates and their dependencies, the data files, where to start reading |
| 3 | [Wire protocol](03-wire-protocol.md) | messages, the schema hash, framing on USB and CAN, streams and credit, faults |
| 4 | [Motion](04-motion.md) | segments and the fixed-point evaluator, bit-exactness, the host planner, the device queue |
| 5 | [Firmware architecture](05-firmware-architecture.md) | execution contexts, shared state, the motion tick, guards and lock-outs, boot, every `unsafe` |
| 6 | [Step output and drivers](06-step-output-and-drivers.md) | the four step outputs, the step limit, enabling drivers, TMC2209 and TMC5160 configuration |
| 6a | [DMA step output on the STM32H7](06a-dma-step-output.md) | the `precise-dma` step output: its rings, timers and stops |
| 7 | [Thermal](07-thermal.md) | sensors, controllers, device-side safety, fans and other switched outputs, LEDs |
| 8 | [Triggered stops, homing and probing](08-triggered-stops.md) | stop groups, the host relay, homing, the eddy probe |
| 9 | [Host](09-host.md) | the layers, the machine's states, the print-time queue, the clock model, print jobs, the daemon, virtual time |
| 10 | [Simulator and tests](10-simulator-and-tests.md) | the simulator, virtual-time tests, Miri, the bench image, the checks |
| 11 | [Build system](11-build-system.md) | how a board file becomes a firmware image, build options, adding a board or chip, the build and flash tool |
| 12 | [Status](12-status.md) | the state of each feature in four words, and the known problems |

## Diagrams

The diagrams are Mermaid. Three kinds of box recur: **host** for code on
the Linux computer, **device** for code on a microcontroller and
**wire** for the links and messages between them. In the firmware
chapter the boxes stand for execution contexts instead. The HTML version
colours each kind and prints a key under the diagram.

## HTML version

```sh
docs/build-html.sh          # writes docs/_site/; open docs/_site/index.html
```

The build needs Node 22. [`docs/tools/README.md`](../tools/README.md)
describes the site and how to publish it.

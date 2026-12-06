# Using Kiseki today

How to build, flash and run Kiseki as it is on `main`: build the tools, put
firmware on a board, configure a printer, and run it on the simulator or on
a board.

**Kiseki is early.** A whole printer runs on the simulator. On real
hardware it has run on one machine, an Ender 3 with an SKR Mini E3 V3.0 and
a BTT Eddy USB; simple test prints (a square, a cube) have come out
without issues. [Hardware status](11-hardware-status.md)
says exactly what has run. Read [Safety and limits](02-safety-and-limits.md)
before connecting motors or heaters, and do not run a real print on the
strength of these pages.

## Pages

| # | page | what it covers |
|---|---|---|
| 1 | [Getting started](01-getting-started.md) | prerequisites, the programs, first commands on the simulator |
| 2 | [Building firmware](04-building-firmware.md) | `cargo build-fw` from a printer config or a board, build options, the RP2040 UF2 |
| 3 | [Flashing](05-flashing.md) | `cargo build-fw --flash` (Katapult over USB and CAN, debug probe, RP2040 ROM), by hand, a healthy boot, troubleshooting |
| 4 | [Talking to a device](10-talking-to-a-device.md) | `kiseki-device`: identify, drivers, motors, bootloader, bench |
| 5 | [Printer configuration](03-printer-configuration.md) | the printer config with a worked example, a second device (Eddy USB), errors, board files |
| 6 | [Running a printer from the command line](07-other-commands.md) | `kiseki-printer` one-shot: `check`, `exec`, `run`; homing, heating, Z tilt, bed mesh, the monitor |
| 7 | [Supported G-code](08-supported-gcode.md) | every command the parser accepts, and what happens to the rest |
| 8 | [Safety and limits](02-safety-and-limits.md) | what the firmware protects against, what it does not, limits |
| 9 | [The daemon](06-running-kiseki.md) | `kiseki-printer` as a daemon, `kiseki-cli`, the console, files, eddy calibration, the web pages |
| 10 | [Hardware status](11-hardware-status.md) | what has run on real hardware, and what has not |
| 11 | [Compared with Klipper](12-compared-with-klipper.md) | how Kiseki differs from Klipper in design, implementation, algorithms and quality gates |
| 12 | [Macros](09-macros.md) | extended G-code macros in the printer config: control lines, expressions, `printer.` names, limits, errors; the pressure-advance tower |

For how the system works inside, see the [developer guide](../dev/README.md).

## HTML version

```sh
docs/build-html.sh          # writes docs/_site/, open docs/_site/index.html
```

See [`docs/tools/README.md`](../tools/README.md).

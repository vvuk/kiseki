# Kiseki user guide

This guide explains how to set up and run Kiseki: install a release (or
build from source), try a simulated printer, describe your printer, put
firmware on its boards and print. [Getting started](01-getting-started.md)
walks through all of it in short steps.

**Kiseki is early, and meant for testers.** A whole printer runs on the
simulator. On real hardware two printers have printed: an Ender 3 printed
simple test files, and a Sovol Zero has printed several objects. Read
[Safety and limits](02-safety-and-limits.md) before you connect motors or
heaters, and see [Hardware status](11-hardware-status.md) for exactly
what has run.

## Chapters

**Start here**

| # | chapter | what it covers |
|---|---|---|
| 1 | [Getting started](01-getting-started.md) | installing a release, a first session on the simulator, a real printer step by step, building from source, the data directory |
| 2 | [Safety and limits](02-safety-and-limits.md) | what the firmware protects against and what it does not |

**Setting up a printer**

| # | chapter | what it covers |
|---|---|---|
| 3 | [Printer configuration](03-printer-configuration.md) | the config file, with a worked example |
| 4 | [Building firmware](04-building-firmware.md) | `ks-fw` (`cargo fw` in a checkout) and the firmware options |
| 5 | [Flashing](05-flashing.md) | writing firmware to a board, building images on another machine, installing Katapult, troubleshooting |

**Using the printer**

| # | chapter | what it covers |
|---|---|---|
| 6 | [Running Kiseki](06-running-kiseki.md) | `ks-printer`, `ks`, the console, printing, homing, calibration, the web pages |
| 7 | [Other commands](07-other-commands.md) | one-shot commands and the monitor |
| 8 | [Supported G-code](08-supported-gcode.md) | every command Kiseki accepts, and what happens to the rest |
| 9 | [Macros](09-macros.md) | your own G-code commands |

**Reference**

| # | chapter | what it covers |
|---|---|---|
| 10 | [Talking to a device](10-talking-to-a-device.md) | `ks-device`, the board-level debug tool |
| 11 | [Hardware status](11-hardware-status.md) | what has run on real hardware |
| 12 | [Compared with Klipper](12-compared-with-klipper.md) | how Kiseki differs in design and implementation |
| 13 | [Fluidd and Mainsail](13-moonraker-shim.md) | `ks-moonraker`, a Moonraker-compatible API for the Klipper front ends |

To learn how Kiseki works inside, read the
[developer guide](../dev/README.md).

## HTML version

```sh
docs/build-html.sh          # writes docs/_site/; open docs/_site/index.html
```

See [`docs/tools/README.md`](../tools/README.md).

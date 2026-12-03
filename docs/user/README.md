# Using Kiseki today

How to build, flash and run Kiseki as it is on `main`. The reader is a
developer who wants to use it: build the tools, put firmware on a board, talk
to it, and run prints on the simulator.

**Read this first.** Kiseki is early. A whole printer runs on the simulator.
On real hardware, one board (BTT SKR Mini E3 V3.0 in an Ender 3) has been
flashed and run with a test config: fans switched, thermistors read,
drivers set up, X and Y moved and homed, a 40 mm square run from G-code.
No heater has been switched, Z and E have not moved, nothing has been
printed, and the daemon and the flash tool have not run against a board.
Every page says near its top whether what it describes has run on hardware. **Do not run a real print on the
strength of these pages**; read [Safety and limits](08-safety-and-limits.md)
before connecting motors or heaters.

Commands on these pages were run while writing them unless marked "not run
while writing this", which means they need hardware and their form was taken
from the code and from `fw/README.md`.

## Pages

| # | page | what it covers |
|---|---|---|
| 1 | [Getting started](01-getting-started.md) | prerequisites, building the host tools, first commands on the simulator |
| 2 | [Building firmware](02-building-firmware.md) | `cargo build-fw` from a printer config or a board, every build option, where the image ends up |
| 3 | [Flashing](03-flashing.md) | `cargo build-fw --flash` (Katapult over USB, debug probe, RP2040 ROM), by hand with Katapult and `dfu-util`, a healthy boot, troubleshooting |
| 4 | [Talking to a device](04-talking-to-a-device.md) | `kiseki-cli` commands against a device or the simulator, with example output |
| 5 | [Printer configuration](05-printer-configuration.md) | the printer config format with a worked example, board files, errors |
| 6 | [Running a print on the simulator](06-running-a-print.md) | G-code files, print jobs, heating, homing, probe calibration, Z tilt, bed mesh, the monitor |
| 7 | [Supported G-code](07-supported-gcode.md) | every command the parser accepts, and what happens to the rest |
| 8 | [Safety and limits](08-safety-and-limits.md) | what the firmware protects against, and what has not been validated |
| 9 | [The daemon](09-daemon.md) | `kiseki-printer`, its command-line client and the web control page, uploads, console lines during a print, one owner per board; simulator, and real devices not yet run on hardware |

For how the system works inside, see the [developer guide](../dev/README.md).

## HTML version

```sh
docs/build-html.sh          # writes docs/_site/, open docs/_site/index.html
```

See [`docs/tools/README.md`](../tools/README.md).

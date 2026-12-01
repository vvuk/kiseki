# Using Kiseki today

How to build, flash and run Kiseki as it is on `main`. The reader is a
developer who wants to use it: build the tools, put firmware on a board, talk
to it, and run prints on the simulator.

**Read this first.** Kiseki is early. A whole printer runs on the simulator.
On real hardware, one board (BTT SKR Mini E3 V3.0) has been flashed and
talked to over USB; no motor has been driven by it, no heater has been
switched, and nothing has been printed. Every page says near its top whether
what it describes has run on hardware. **Do not run a real print on the
strength of these pages**; read [Safety and limits](08-safety-and-limits.md)
before connecting motors or heaters.

Commands on these pages were run while writing them unless marked "not run
while writing this", which means they need hardware and their form was taken
from the code and from `fw/README.md`.

## Pages

| # | page | what it covers |
|---|---|---|
| 1 | [Getting started](01-getting-started.md) | prerequisites, building the host tools, first commands on the simulator |
| 2 | [Building firmware](02-building-firmware.md) | the build command per board, every build option, where the image ends up |
| 3 | [Flashing](03-flashing.md) | debug probe, Katapult over USB and CAN, a healthy boot, troubleshooting |
| 4 | [Talking to a device](04-talking-to-a-device.md) | `kiseki-cli` commands against a device or the simulator, with example output |
| 5 | [Printer configuration](05-printer-configuration.md) | the printer config format with a worked example, board files, errors |
| 6 | [Running a print on the simulator](06-running-a-print.md) | G-code files, print jobs, heating, homing, probe calibration, Z tilt, bed mesh, the monitor |
| 7 | [Supported G-code](07-supported-gcode.md) | every command the parser accepts, and what happens to the rest |
| 8 | [Safety and limits](08-safety-and-limits.md) | what the firmware protects against, and what has not been validated |
| 9 | [The daemon](09-daemon.md) | `kiseki-daemon`, its command-line client and the web control page; simulator, and real devices not yet run on hardware |

For how the system works inside, see the [developer guide](../dev/README.md).

## HTML version

```sh
docs/build-html.sh          # writes docs/_site/, open docs/_site/index.html
```

See [`docs/tools/README.md`](../tools/README.md).

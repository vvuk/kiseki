# Kiseki user guide

Kiseki is control software for 3D printers. A host program on a small
Linux computer reads G-code and plans every move. Firmware on the
printer's controller boards carries the moves out. This guide explains
how to install Kiseki, describe your printer to it, put the firmware on
your boards, and print.

You can try all of it without a printer. Kiseki includes a simulator
that runs a complete printer on your computer, and
[Getting started](01-getting-started.md) begins there.

Kiseki is young. Two printers print with it, and some features have not
yet been used on a real machine.
[Hardware status](14-hardware-status.md) says which. Read
[Safety and limits](02-safety-and-limits.md) before you connect motors
or heaters.

[![Discord](https://img.shields.io/badge/Discord-join%20the%20chat-5865F2?logo=discord&logoColor=white)](https://discord.gg/E65Nm6PwWa)

Questions, test reports and discussion go on the
[Kiseki Discord](https://discord.gg/E65Nm6PwWa).

## Chapters

**Starting out**

| | chapter | what it covers |
|---|---|---|
| 1 | [Getting started](01-getting-started.md) | installing a release, a first session on the simulator, setting up a real printer |
| 2 | [Safety and limits](02-safety-and-limits.md) | what the firmware protects against, and what it does not |
| 20 | [Migrating from Klipper](20-migrating-from-klipper.md) | moving a printer from Klipper: the config, the boards, macros and calibration values, and the way back |

**Setting up a printer**

| | chapter | what it covers |
|---|---|---|
| 3 | [Printer configuration](03-printer-configuration.md) | board files and printer configs, and what each says |
| 3a | [Configuration overview](03a-configuration-overview.md) | every top-level node, with a link to its description |
| 3b | [An example board configuration](03b-example-board.md) | one board file, section by section |
| 3c | [An example printer configuration](03c-example-printer.md) | one printer config, section by section |
| 3d | [Your own printer's file](03d-your-own-printers-file.md) | the shipped configs, includes, saved data, checking a config |
| 3e | [Devices and links](03e-devices-and-links.md) | boards, links, device ids, jumpers, buses |
| 3f | [Motion](03f-motion.md) | kinematics, steppers, the extruder, axes, homing, input shaping |
| 3g | [Heaters, fans and lights](03g-heaters-fans-and-lights.md) | heaters, fans, temperature sensors, LEDs |
| 3h | [Probes and bed levelling](03h-probes-and-bed-levelling.md) | how the bed is measured, bed mesh, Z tilt |
| 3i | [Other settings](03i-other-settings.md) | the G-code offset, excluded objects, macros, the accelerometer |
| 3j | [A mainboard as the CAN adapter](03j-can-adapter.md) | a mainboard that carries the CAN bus to the host |
| 4 | [Building firmware](04-building-firmware.md) | making a firmware image for each board |
| 5 | [Flashing](05-flashing.md) | writing an image to a board |

**Sensors**

| | chapter | what it covers |
|---|---|---|
| 19 | [Sensors](19-sensors.md) | which sensors there are, choosing what Z homes on |
| 19a | [Eddy probe](19a-eddy-probe.md) | homing Z and measuring the bed without touching it |
| 19b | [Load cell](19b-load-cell.md) | homing Z and measuring the bed with the nozzle |
| 19c | [Endstops and switch probes](19c-endstops-and-switch-probes.md) | switches that home an axis or measure the bed |
| 19d | [Sensorless homing](19d-sensorless-homing.md) | homing on a motor's stall |
| 19e | [Accelerometer](19e-accelerometer.md) | measuring resonances for input shaping |
| 19f | [Temperature sensors](19f-temperature-sensors.md) | sensor types, sensors without a heater |

**Using the printer**

| | chapter | what it covers |
|---|---|---|
| 6 | [Running Kiseki](06-running-kiseki.md) | the daemon, the `ks` command, the console, printing, homing |
| 7 | [The web interface](07-web-interface.md) | the pages the daemon serves to a browser |
| 8 | [The terminal interface](08-terminal-interface.md) | `ks-tui`, the full-screen front end for a terminal |
| 9 | [Calibration](09-calibration.md) | what to calibrate and when; heaters, Z tilt, bed mesh |
| 10 | [Other commands](10-other-commands.md) | running a file without the daemon, the monitor |

**Reference**

| | chapter | what it covers |
|---|---|---|
| 11 | [Supported G-code](11-supported-gcode.md) | every command Kiseki accepts |
| 12 | [Macros](12-macros.md) | writing your own G-code commands |
| 13 | [Talking to a device](13-talking-to-a-device.md) | `ks-device`, the tool for one board |
| 14 | [Hardware status](14-hardware-status.md) | which boards and features have run on real printers |
| 15 | [Compared with Klipper](15-compared-with-klipper.md) | how Kiseki's design differs |
| 16 | [Fluidd and Mainsail](16-moonraker-shim.md) | using the Klipper web front ends with Kiseki |
| 17 | [The touchscreen interface](17-touchscreen-interface.md) | `ks-gui`, the front end for a display on the printer |
| 18 | [Writing a plugin](18-writing-a-plugin.md) | a plugin with commands and a motion stage, step by step |

The [developer guide](../dev/README.md) explains how Kiseki works
inside.

## Reading this guide as a web site

The guide is plain Markdown. `docs/build-html.sh` turns it into a static
site in `docs/_site/`, with navigation and rendered diagrams
([`docs/tools/README.md`](../tools/README.md)).

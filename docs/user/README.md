# Kiseki user guide

Kiseki is control software for 3D printers. A host program on a small
Linux computer reads G-code and plans every move. Firmware on the
printer's controller boards carries the moves out. This guide explains
how to install Kiseki, describe your printer to it, put the firmware on
your boards, and print.

You can try all of it without a printer. Kiseki includes a simulator
that runs a complete printer on your computer, and
[Getting started](01-getting-started.md) begins there.

> **Notice:** Kiseki is an early project. Read
> [Safety and limits](14a-safety-and-limits.md) before you connect motors
> or heaters.

[![Discord](https://img.shields.io/badge/Discord-join%20the%20chat-5865F2?logo=discord&logoColor=white)](https://discord.gg/E65Nm6PwWa)

Questions, test reports and discussion go on the
[Kiseki Discord](https://discord.gg/E65Nm6PwWa).

## Chapters

**Starting out**

| | chapter | what it covers |
|---|---|---|
| 1 | [Getting started](01-getting-started.md) | installing Kiseki, a first session on the simulator |
| 2 | [Setting up your printer](02-setting-up-your-printer.md) | the steps from a fresh install to the first print |
| 2a | [Migrating from Klipper](02a-migrating-from-klipper.md) | moving a printer from Klipper, and the way back |
| 2b | [Slicer configuration](02b-slicer-configuration.md) | setting up OrcaSlicer, and the start and end G-code |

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
| 4a | [Building on another machine](04a-building-on-another-machine.md) | when the printer's computer cannot build |
| 5 | [Flashing](05-flashing.md) | writing an image to a board |
| 5a | [Backing up and restoring firmware](05a-backing-up-firmware.md) | keeping a board's old firmware, and putting it back |

**Using the printer**

| | chapter | what it covers |
|---|---|---|
| 6 | [Running Kiseki](06-running-kiseki.md) | the daemon and its service, states, faults, who may connect |
| 6a | [Access in detail](06a-access-in-detail.md) | the exact rules for passwords, tokens and web pages |
| 7 | [The web interface](07-web-interface.md) | the pages the daemon serves to a browser |
| 8 | [The terminal interface](08-terminal-interface.md) | `ks-tui`, the full-screen interface for a terminal |
| 9 | [The touchscreen interface](09-touchscreen-interface.md) | `ks-gui`, the interface for a display on the printer |
| 10 | [The ks tool](10-ks-tool.md) | `ks`, for scripts and for looking into a problem |

**Getting good prints**

| | chapter | what it covers |
|---|---|---|
| 11 | [Calibration](11-calibration.md) | what to calibrate and when; heaters, Z tilt, bed mesh |
| 12 | [Macros](12-macros.md) | writing your own G-code commands |
| 13 | [Sensors](13-sensors.md) | which sensors there are, homing, choosing what Z homes on |
| 13a | [Eddy probe](13a-eddy-probe.md) | homing Z and measuring the bed without touching it |
| 13b | [Load cell](13b-load-cell.md) | homing Z and measuring the bed with the nozzle |
| 13c | [Endstops and switch probes](13c-endstops-and-switch-probes.md) | switches that home an axis or measure the bed |
| 13d | [Sensorless homing](13d-sensorless-homing.md) | homing on a motor's stall |
| 13e | [Accelerometer](13e-accelerometer.md) | measuring resonances for input shaping |
| 13f | [Temperature sensors](13f-temperature-sensors.md) | sensor types, sensors without a heater |

**Reference and extensions**

| | chapter | what it covers |
|---|---|---|
| 14 | [Reference](14-reference.md) | the reference pages |
| 14a | [Safety and limits](14a-safety-and-limits.md) | what the firmware protects against, and what it does not |
| 14b | [Supported G-code](14b-supported-gcode.md) | every command Kiseki accepts |
| 14c | [Other command line tools](14c-other-command-line-tools.md) | `ks-printer`, `ks-fw` and `ks-device` |
| 14d | [Installer](14d-installer.md) | what the installer does, release packages, the data directory |
| 14e | [Hardware status](14e-hardware-status.md) | the supported boards and features, and their state |
| 14f | [Compared with Klipper](14f-compared-with-klipper.md) | how Kiseki's design differs |
| 14g | [The API](14g-api.md) | controlling the printer from your own programs |
| 15 | [Writing a plugin](15-writing-a-plugin.md) | a plugin with commands and a motion stage, step by step |
| 16 | [Fluidd and Mainsail](16-fluidd-and-mainsail.md) | using the Klipper web front ends with Kiseki |

The [developer guide](../dev/README.md) explains how Kiseki works
inside.

## Reading this guide as a web site

The guide is plain Markdown. `docs/build-html.sh` turns it into a static
site in `docs/_site/`, with navigation and rendered diagrams
([`docs/tools/README.md`](../tools/README.md)).

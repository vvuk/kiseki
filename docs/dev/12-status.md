# 12. Status

This chapter says how far each part of Kiseki has come. It is a summary
by area. The account of how a feature was built is in its issue.
[Hardware status](../user/14e-hardware-status.md) gives the state of the
boards and features on hardware.

Three words describe a feature's state:

| word | meaning |
|---|---|
| built | implemented |
| partly built | some of the design is implemented; the row says which part |
| designed | a proposal or an issue has the design; nothing is implemented |

## Printers

The **Sovol Zero** is a CoreXY machine with two boards. Its main board is
on USB and also serves as the CAN adapter for the toolhead board. Z homes
on the toolhead's eddy probe. Its config,
`configs/printers/sovol-zero.kdl`, uses `precise-dma` step output.

The **Ender 3** has a BTT SKR Mini E3 V3.0 and a BTT Eddy USB probe,
both on USB. Its config is
`configs/printers/ender3-skr-mini-eddy.kdl`.

The **Voron Trident** has a Manta M8P and two EBB36 toolhead boards. X and
Y home without switches, and Z on a switch. Its config is
`configs/printers/trident-manta-ebb36.kdl`.

The **Sovol SV06 ACE** has its main board on a UART of the printer's own
Linux host and its toolhead on USB. Z homes on the toolhead's load cell,
and two Z motors level the gantry. Its config is
`configs/printers/sovol-sv06-ace.kdl`.

## Boards

| board | chip | link | state |
|---|---|---|---|
| BTT SKR Mini E3 V3.0 | STM32G0B1 | USB | built |
| BTT Eddy USB | RP2040 | USB | built |
| Cartographer V3 | STM32F042 | USB or CAN | partly built: the eddy probe and the accelerometer; not its thermistor and status LED |
| Sovol Zero main board | STM32H750 | USB, with a CAN bridge | built |
| Sovol Zero toolhead | STM32F103 | CAN | built |
| BTT EBB36 CAN V1.2 | STM32G0B1 | CAN or USB | built |
| BTT Manta M8P V2.0 | STM32H723 | USB, with a CAN bridge | built |
| BTT Octopus V1.1 | STM32H723 | USB, with a CAN bridge | built |
| none (a build-check fixture) | STM32H743 | USB, with a CAN bridge | built |
| BTT Octopus V1.1 | STM32F407, F446, F429 | USB or CAN | built; the firmware does not measure the crystal: check that the F407's or F429's is 12 MHz |
| Sovol SV06 ACE main board | GD32F425 | UART | built |
| Sovol SV06 ACE toolhead | STM32F103CB | USB | built |
| Sovol SV06 ACE built-in host (a process, `kiseki-linux`) | Linux | socket pair | built |
| BTT SKR Pico V1.0 | RP2040 | USB | built |
| Sovol SV08 main board | STM32F103VE | USB | built; burst limit 2 steps per tick with six motors, 8 with the four Z as a joined motor group (estimates) |
| Sovol SV08 toolhead | STM32F103CB | USB | partly built: the image builds; its board facts (heater and fan polarity, thermistor pull-up, driver values) are placeholders |
| Mellow Fly SHT36 V3, Plus, Max | RP2040 | USB or CAN | built; the RGB chain on USB only |

The two SV06 ACE boards have board files and a printer config. The main
board's image builds from that config: its GD32F425 as part of the
STM32F4 family, with the UART host link and its four drivers on
single-wire lines; the toolhead's as the STM32F103CB, on USB, with its
extruder's driver on a USART single wire. It boots behind Katapult at 8
KiB over USB, which needs a 128 KiB flash window for the image. The SKR
Pico has a board file, its RP2040 build options and a simulated printer
(`configs/sim/cartesian-skr-pico.kdl`); its image drives the four motors
and their TMC2209s, the heaters, the fans on PWM slices, the
thermistors, the inputs and the RGB LED chain, with the motion tick and
the burst step output on core 1; a `motors-only` bench image drives the
motors only. What is not built on the RP2040 is listed in
[`docs/rp2040.md`](../rp2040.md) "What the image drives".

The SV08 and SHT36 V3 boards have board files. The only printer config is
the owner's (`configs/machines/buzzard.kdl`): the SV08 main board, and on
CAN an SHT36 V3 Max and a Cartographer V3 as the Z probe. The SV08
toolhead's image builds from its board file (the STM32F103CB on USB, its
extruder's driver on the USART3 single wire). The SV08 main board's
STM32F103VE is a build target with its six driver lines (TIM6/TIM7 and DMA2)
and its six motors on four STEP ports (burst over several ports, 2 steps per
10 kHz tick with all six driven: an estimate). The whole board's image
builds within the F103 frame and size budgets
([`fw/README.md`](../../fw/README.md) "Sovol SV08 boards"). The SHT36 V3's
image builds from its board file for USB and CAN, its extruder's driver on a
PIO line and its SPI sensors on a bit-banged bus
([`docs/rp2040.md`](../rp2040.md) "Sensors on SPI").

Image sizes and their budgets are in "Size" in
[`fw/README.md`](../../fw/README.md).

## Firmware

| feature | state | read |
|---|---|---|
| boot, identify, clock synchronisation | built | [chapter 3](03-wire-protocol.md) |
| USB link (STM32G0, STM32H7, RP2040) | built | [chapter 3](03-wire-protocol.md) |
| CAN link on the STM32F103 | built | [chapter 3](03-wire-protocol.md) |
| CAN link on the STM32G0 (EBB36) | built | [chapter 3](03-wire-protocol.md) |
| CAN link on the STM32F4 (Octopus V1.1 F407, F446, F429) | built | `fw/README.md` "STM32F4 and GD32F425" |
| CAN link on the RP2040, the controller by PIO (SHT36 V3) | built | `docs/rp2040.md` "CAN link" |
| flashing an RP2040 over CAN through its Katapult (SHT36 V3) | built | `docs/rp2040.md` "Behind Katapult" |
| USB link on the STM32F103 (SV06 ACE toolhead) | built | `fw/README.md` |
| UART link on the STM32F4 (SV06 ACE main board) | built | `fw/README.md` "UART link" |
| CAN bridge in a main board, STM32H750 | built | `docs/gs-usb-interface.md` |
| CAN bridge in a main board, STM32H723 | built | `docs/gs-usb-interface.md` |
| `burst` step output | built | [chapter 6](06-step-output-and-drivers.md) |
| `burst` and `precise-dma` with a step on both STEP edges (`step-edges "both"`) | built | `docs/motion.md` "A step on both STEP edges", `docs/dev/06a-dma-step-output.md` |
| `precise-dma` step output (STM32H7) | built | [chapter 6a](06a-dma-step-output.md) |
| `precise-pio` step output (RP2040) | built; the simulator runs it as `burst` | [rp2040.md](../rp2040.md) |
| `precise-ring` step output (every STM32 family, experimental) | built | [chapter 6](06-step-output-and-drivers.md), `docs/motion.md` "Precise-ring step output" |
| motor groups: the steppers of one axis on one step schedule (every step output: `burst`, `precise-ring`, `precise-dma`, `precise-pio`) | built | `docs/host-architecture.md` "Motor groups", [chapter 6](06-step-output-and-drivers.md) |
| TMC2209 on a shared UART | built | `docs/tmc2209.md` |
| TMC2209 on a USART single wire (STM32F103) | built | `docs/tmc2209.md` "Single wire on the STM32F103" |
| TMC2209 on a line of its own (H750, F103) | built | `docs/tmc2209.md` "Socket lines" |
| TMC2209 on a line of its own (STM32F4, GD32F425) | built | `docs/tmc2209.md` "Socket lines" |
| TMC2209 socket modules on the H723 | built | `docs/tmc2209.md` "Socket lines" |
| TMC5160 on SPI, soldered (Sovol Zero) | built | `docs/tmc5160.md` |
| TMC5160 socket modules (Manta, Octopus) | built | `docs/tmc5160.md` |
| driver current changed on an enabled motor | built | `docs/tmc2209.md` |
| `SET_TMC_FIELD`: TOFF of a running TMC2209 or TMC5160 (0: bridges off, steps still run) | built | `docs/tmc2209.md` "Changing one field" |
| driver registers for plugins (`driver.reg.*`: read, and the TMC5160's microstep table written), motor events and reference epochs | built | `docs/host-architecture.md` "Driver registers", "Motor references" |
| hardware watchdog | built | [chapter 5](05-firmware-architecture.md) |
| RP2040 image run from SRAM, stack below it; safe pin levels from the first microseconds of the boot and on every fault path; watchdog reset scope checked | built | `docs/rp2040.md` "Image in SRAM", "Safe states" |
| RP2040 motors (SKR Pico): burst output with cycle-counted pulse waits, TMC2209s on UART1, step limit 40 (25 with `precise-pio`), analyser mirrors on GPIO0, GPIO1, GPIO29; the `bench-stream` image with core 1's tick statistics (`ks-device tick-bench`) and `steps-per-tick-limit` | built | `docs/rp2040.md` "Motors", "Step pulse timing", "Tick statistics and the bench image" |
| RP2040 motion tick on core 1 (every RP2040 image): the motion state pinned to core 1, no critical section or log on core 1 and its stack use bounded (both checked on the code), the doorbell to core 0, faults on either core force the pins and stop or tell the other, watchdog fed only while core 1 ticks | built | `docs/rp2040.md` "Two cores" |
| motors released when the host is lost | built | `docs/protocol.md` "Host liveness" |
| overrun guard, lock-outs, panic handling | built | [chapter 5](05-firmware-architecture.md) |
| one host process per device, by lock file | built | `docs/protocol.md` |
| ADXL345 accelerometer (STM32G0, STM32F042) | built | `fw/README.md` "Accelerometer", "STM32F042" |
| LIS2DW12 accelerometer (STM32G0, F103, RP2040; on a bit-banged SPI bus on the F103 and the RP2040, and wherever it shares its wires with an RTD converter) | built | `fw/README.md` "Accelerometer" |
| ADXL345 or LIS2DW12 on the Linux host's SPI, read by a process the daemon starts | built | `docs/board-definition.md` "A sensor on the Linux host" |
| addressable LEDs (STM32G0; RP2040 on a PIO state machine) | built | `docs/thermal.md` "Addressable LEDs" |
| analyser mirror pins | built | `docs/config.md` "Analyser mirror pins" |

## Motion

| feature | state | read |
|---|---|---|
| cartesian and CoreXY kinematics | built | [chapter 4](04-motion.md) |
| bit-exact segment streaming with credit; lost segments sent again | built | `docs/motion.md`, `docs/protocol.md` "Lost segments" |
| print-time queue with lookahead; the extruder as a motion axis | built | `docs/host-architecture.md` |
| cubic segments for dense stretches | built | `docs/motion.md` |
| queue-time segment budget per motor; device queues of 127 segments (64 on the STM32F103, which runs dense curves slower) | built | `docs/host-architecture.md` "Segment rate limits" |
| input shaping (zv, mzv, zvd) | built | `docs/host-architecture.md` |
| pressure advance | built | `docs/host-architecture.md` |
| arcs (`G2`, `G3`) | built | user guide, [Supported G-code](../user/14b-supported-gcode.md) |
| firmware retraction (`G10`, `G11`) | built | `docs/config.md` "Firmware retraction" |
| velocity limits, speed and flow factors | built | `docs/host-architecture.md` |
| live G-code offset | built | `docs/config.md` |
| excluding an object | built | user guide, [Supported G-code](../user/14b-supported-gcode.md) |
| resonance measurement and shaper suggestion | built | user guide, [Accelerometer](../user/13e-accelerometer.md) |

## Homing and probing

| feature | state | read |
|---|---|---|
| homing on endstop switches | built | [chapter 8](08-triggered-stops.md) |
| emergency stop button on a device input (`emergency-stop`) | built | `docs/config.md` "Emergency stop button" |
| sensorless homing, `STALLGUARD_TUNE` | built | `docs/triggered-stops.md` |
| homing `hop` (5 mm by default for Z) and the Z `xy-speed` | built | `docs/config.md` "Axes, endstops and homing" |
| eddy probe on a board of its own (Eddy USB), stop relayed by the host | built | `docs/eddy-probe.md`, `docs/rp2040.md` |
| eddy probe on a sensor-only device (Cartographer V3), stop relayed by the host | built | `docs/eddy-probe.md` "Sensor-only devices" |
| eddy probe on the toolhead board's I2C (STM32F103) | built | `docs/eddy-probe.md` |
| eddy probe on the I2C of an SKR or EBB36 | built | `docs/eddy-probe.md` |
| load cell (HX711): device trigger, stream, tare, contact fit | built: wire, device trigger, simulator, STM32 reader (`load-cell` option), board and printer-config nodes with the speed check, configured at bring-up and recover, `LOAD_CELL_READ` summary of raw readings, Z homing and probing by the contact fit (`endstop load-cell=`), `LOAD_CELL_CALIBRATE_DELAY`, raw readings with tare and trigger on the monitor feed, in recordings and the web Load cell panel | `docs/load-cell.md` |
| eddy calibration | built | `docs/eddy-probe.md` |
| Z homing by the eddy probe | built | `docs/eddy-probe.md` |
| Z homing by eddy tap (`HOME_AXIS Z METHOD=tap`) with the contact trigger on the device, the correction of the probe's drift after it, `METHOD=tap` for `PROBE`, the bed mesh, Z tilt and the quad gantry level, and the measured sensitivity and saved Z offset, in `ks`, the terminal UI, the touch screen and the web page | built | `docs/eddy-probe.md` "Tap", "Probing by tap", "Correction" |
| eddy travel guard | built | `docs/host-architecture.md` |
| switch probe, `probe-at`, `PROBE` with `probes.<name>.last` | built | `docs/triggered-stops.md` |
| Z tilt, with a switch or eddy probe, with coarse steps, with two or more Z motors | built | `docs/host-architecture.md` |
| quad gantry level (four Z motors), with a switch probe, load cell or eddy probe | built | `docs/host-architecture.md` |
| bed mesh, whole bed or the print's region | built | `docs/host-architecture.md` |
| bed mesh scanned while moving, with the eddy probe | built | `docs/eddy-probe.md` |
| `force-move` | built | `docs/host-architecture.md` |

## Thermal

| feature | state | read |
|---|---|---|
| thermistors | built | `docs/thermal.md` |
| PT100 and PT1000 on a MAX31865 (every chip family) | built | `docs/thermal.md` "RTD converters" |
| bang-bang control | built | `docs/thermal.md` |
| model-based control, `heater calibrate` | built | `docs/thermal.md` |
| PID control, `heater calibrate --pid` | built | `docs/thermal.md` "Calibration (PID)" |
| device-side limits and deadlines, runaway monitor | built | `docs/thermal.md` |
| fans on hardware PWM; fans bound to heaters and motors | built | `docs/thermal.md` "Bound fans" |
| single-colour LEDs | built | `docs/thermal.md` "LEDs" |
| heater commands from G-code (`SET_HEATER_TEMPERATURE`, `TEMPERATURE_WAIT`, `TURN_OFF_HEATERS`) | built | `docs/thermal.md` |

## Host

| feature | state | read |
|---|---|---|
| daemon: bring-up, emergency stop, recover, reconnect, shutdown | built | [chapter 9](09-host.md) |
| daemon as a systemd user unit | built | user guide, [Running Kiseki](../user/06-running-kiseki.md) |
| print jobs: upload, print, pause, cancel, the job journal | built | [chapter 9](09-host.md) |
| console lines during a print | built | [chapter 9](09-host.md) |
| config reload | built | [chapter 9](09-host.md) |
| idle timeout: motors released, heaters and free fans off (`idle-timeout`) | built | `docs/host-architecture.md` "Idle timeout" |
| one-shot modes `check`, `run`, `exec` | built | user guide, [Other command line tools](../user/14c-other-command-line-tools.md) |
| macros | built | user guide, [Macros](../user/12-macros.md) |
| API object model; macro names from it | built | [chapter 9](09-host.md) "The object model" |
| actions that do not wait for the queue (heater and fan targets, factors) | built | [chapter 9](09-host.md) "Typed methods for the panels" |
| password and API tokens | built | [chapter 9](09-host.md) |
| saved data (`depends-on`; the eddy, load cell, heater and input shaper results) | built | `docs/config.md` "Saved data" |
| overlays: named sets of settings, for a build plate or a filament | partly built: the `overlay` node, its checks and `check --overlay`; not the loading and unloading while the printer runs | `docs/config.md` "Overlays", `docs/proposals/config-overlays-proposal.md` |
| the `toolhead` node: extruder, hotend heater and part fan of one toolhead | built: the config node, the machine's active toolhead (E axis, cold-extrusion heater, per-toolhead pressure advance), `T<n>` of the one toolhead, `M104`/`M109 T<n>`, M106 through it; the API's `toolheads.t<n>` with name, tool number and relations, Moonraker's `extruder`/`extruder<n>`, the web, `ks-tui` and `ks-gui` find the hotend and part fan through the toolhead. Tool changing is not built | `docs/config.md` "Toolhead", `docs/host-architecture.md` "The active toolhead", `docs/dev/09-host.md` "The object model" |
| telemetry, the monitor feed, recordings and replay | built | `docs/monitor.md` |
| sessions: a series of moves and G-code from one API client (`session.*`, `motion.position`) | built | [chapter 9](09-host.md) |
| motion history: the toolhead and every motor at a past time (`motion.history`) | built | `docs/host-architecture.md` "Motion history" |
| plugins | partly built: manifests are read and checked at config load, and the daemon serves a plugin's commands through an extension host with its `needs` enforced. The daemon starts and supervises a plugin's program (`extension exec=`), and a program in Rust uses the crate `kiseki-ext`. A plugin's `motor-offset` motion stage is loaded from its shared library, and the plugin's program configures, clears and controls it. A command that promises not to move runs during a print without a stop. `examples/plugins/lag-compensation` is a complete example. A phase correction plugin can be built outside this repository on the same interface. A plugin samples an accelerometer while its session moves, gets the print times of its moves and the position at any past time, has a data directory, and sets its own state. A plugin's methods are not built | `docs/proposals/plugin-interface-proposal.md`, [chapter 9](09-host.md), `docs/host-architecture.md` "Motor-offset stages" |
| what the printer can do, reported in the API (the `capabilities` object, probe kinds, accelerometers, how each axis homes) | built: the daemon and API side (the `capabilities` object, the static facts on the objects, the machine's refusals sharing its rules); the web interface disables Measure mesh, Level Z, the resonance check and measurement per axis and an axis's Home with the daemon's reason, and takes heater roles from their kind; `ks-gui`'s Calibrate lists only the pages the config allows, with Measure per axis; `ks-tui`'s Calibrate keys are dimmed with the reason | `docs/dev/09-host.md` "The object model", `docs/user/07-web-interface.md`, `docs/user/09-touchscreen-interface.md`, `docs/user/08-terminal-interface.md` |
| extensions in Python | designed | `docs/proposals/extensions-proposal.md` |

## Front ends

| feature | state | read |
|---|---|---|
| `ks`, `ks console` | built | user guide, [The ks tool](../user/10-ks-tool.md) |
| web interface: Dashboard, Monitor and Calibrate tabs, your own tabs, phone layout, camera panel | built | `web/README.md`, user guide, [The web interface](../user/07-web-interface.md) |
| Setup: a web page that writes the printer config and board files (tree, forms, raw KDL, printer builder) and flashes the devices | partly built: the daemon's side (the config's state with structured diagnostics, `serve` with no config, the `setup.*` file API, validation of drafts, lossless edits), the schema files with their drift tests and the API methods `setup.schema` and `setup.board_resources`, and the page at `/setup/` (home, tree, form and raw KDL editor, saving and applying, the printer builder: components, checklist, board-aware pickers, new printer from a board; the board editor: the chip picker and what follows from the chip, pin pickers over the pins Kiseki's chip tables know with each pin's users on the board, the board hash and build target, boards based on a shipped board (each base and the file it came from), blank boards with the required nodes; `setup.chips`, `setup.chip_pins`), and its Firmware tab (per device the build the config needs, what the device ran at bring-up, saved images, the request and images zips, the commands for flashing by hand; `serve --fw-tool`), and flashing a device from the page as a daemon job (Katapult USB, CAN and UART, RP2040 ROM: dry run, typed confirmation, the tool's log, the session ended and brought back, what the board was left in and the way back per method); building on the host is designed | `docs/config.md` "Editing the config over the API", `web/README.md` "Setup", `docs/proposals/config-ui-proposal.md` |
| `ks-tui` | built: the shell, the emergency stop (Ctrl-\ twice, or the STOP chip clicked twice), every tab, layouts from 200 x 60 down to the compact view, light and dark themes, 24-bit, 256, 16 and no colour, ASCII, the mouse, the `tui.kdl` settings file, Sixel, kitty and iTerm2 pictures of the mesh and the zoomed charts | user guide, [The terminal interface](../user/08-terminal-interface.md) |
| `ks-gui`, the touchscreen front end on the Linux framebuffer, built on Slint | built: the session with reconnection, the glance (from 120 x 120), small, medium, large and strip layouts, the settings file's `layout` block with panel sizes measured and `--check-settings` against the display, rotation by quarter turns for the picture and the touches, a BGR channel order, the performance levels, Home, Heat with the number pad and presets, Move, the live tune, Files, the macros, More, Calibrate, the settings file `gui.kdl`, the questions, the two-tap emergency stop on its own thread and connection with a guard over the controls near it, the halt banner, dimming, touch input from an input event device, the release package with its licences and the service unit. | `crates/kiseki-gui/README.md`, `docs/user/09-touchscreen-interface.md` |
| `ks monitor` | built (on a terminal it starts `ks-tui`'s Monitor tab) | `docs/monitor.md` |
| uploads and print starts from slicers (OctoPrint's protocol) | built | user guide, [Slicer configuration](../user/02b-slicer-configuration.md#send-a-print), [chapter 9](09-host.md) |
| `ks-moonraker` | built | user guide, [Fluidd and Mainsail](../user/16-fluidd-and-mainsail.md) |
| `ks-device` | built | user guide, [Other command line tools](../user/14c-other-command-line-tools.md) |

## Building and flashing

| feature | state | read |
|---|---|---|
| `cargo fw build` from a printer config or a board | built | [chapter 11](11-build-system.md) |
| build hash and image id checked at connect and at flash | built | [chapter 11](11-build-system.md) |
| flashing through Katapult over USB | built | user guide, [Flashing](../user/05-flashing.md) |
| flashing through Katapult over CAN, a board already waiting in Katapult | built | user guide, [Flashing](../user/05-flashing.md) |
| flashing through Katapult over CAN, the reset into Katapult from a running Kiseki image | built | user guide, [Flashing](../user/05-flashing.md) |
| flashing through Katapult over a UART | built | user guide, [Flashing](../user/05-flashing.md) |
| moving a board from Klipper to Kiseki in one run, over CAN, USB or a UART | built | user guide, [Flashing](../user/05-flashing.md) |
| flashing through the RP2040 ROM bootloader | built | user guide, [Flashing](../user/05-flashing.md) |
| flashing with a debug probe; `--uf2-dir` | built | user guide, [Flashing](../user/05-flashing.md) |
| flashing every device of a printer in one run | built | user guide, [Flashing](../user/05-flashing.md) |
| saved images; images built on another machine | built | user guide, [Building on another machine](../user/04a-building-on-another-machine.md) |
| reading a board's firmware through Katapult into a file (`ks-fw backup`), and before `ks-fw flash` writes a board that does not run Kiseki; writing such a backup back (`ks-fw restore`); every device of a printer in one run | built | user guide, [Backing up and restoring firmware](../user/05a-backing-up-firmware.md) |
| release package and installer | built | user guide, [Installer](../user/14d-installer.md) |
| host programs cross-built for a Raspberry Pi | built | `docs/development.md` |

## Designed, not built

| subject | design |
|---|---|
| Python extensions | `docs/proposals/extensions-proposal.md` |
| building firmware on the printer's host from the Setup page | `docs/proposals/config-ui-proposal.md` |
| for plugins: excitation, waits, more sources of their streams (the trace of a motion stage among them), artifacts, API methods, hooks | `docs/proposals/plugin-interface-proposal.md` |
| a stop broadcast on CAN | `docs/triggered-stops.md` |
| housekeeping in an interrupt of its own | issue K-1345 |
| the simulator's model of the `precise-pio` output's timing (it runs that output as `burst`) | issue K-1078 |
| lighter USB traffic on a shared hub | `docs/proposals/usb-traffic-proposal.md` |
| the CAN link on the RP2350 | issue K-1347 |
| a firmware backup of an RP2040 through its ROM bootloader | issue K-1165 |
| conditionals in a config | `docs/config.md` |

## Known problems

These are the defects and gaps most likely to matter. The tracker has
the complete list under the label `bug`.

**Safety**

| issue | problem |
|---|---|
| K-36 | No output is bound to the thermal power cut-off, so a heater whose switch has failed shorted cannot be disconnected. |
| K-15 | A driver that resets by itself, as after a dip in motor supply, is still taken to be configured. Nothing polls its status. |
| K-97 | The firmware has no stack high-water mark. On the STM32G0 a stack overflow is not caught. |
| K-364 | A trigger that arrives just after a triggered move's wait ends can reach a motor device that is already disarmed, and the move then reports `StopUnconfirmed`. The host now disarms the sensor's device first to narrow that gap. |
| K-613 | Reach checks during homing use coordinates that are not yet homed. |

**Links and timing**

| issue | problem |
|---|---|
| K-511 | On a hub shared with other full-speed devices, as on the Trident's host, bursts of USB traffic can stall the link. |
| K-128 | Clock-rate estimates on the SKR differ between runs by more than expected. |
| K-363 | The clock model of the Eddy USB is two to five times less certain than the SKR's. |
| K-14 | A link whose two directions differ in delay biases the clock model. |
| K-59 | With the queue's pending limit below 250 ms, a CAN device no longer holds 100 ms of queued motion. |
| K-101 | Periodic messages such as thermal reports can starve under a flood of requests. |
| K-31 | `recover` does not rediscover a CAN device that reset during the session. |
| K-100 | A chip fault during clock setup can keep the link down, because the waits inside Embassy's start-up have no bound. |

**Boards**

| issue | problem |
|---|---|
| K-378 | The EBB36 image with the eddy probe bus does not fit beside Katapult. |
| K-514 | A Manta reset into Katapult sometimes does not enumerate on USB. |
| K-597 | On the H750 the clock recovery system never locks to USB start-of-frame. |
| K-991 | The UART host link is built for the STM32F4 only. |
| K-994 | A UART has no session signal: each start, reload or reconnect of `ks-printer` waits the UART board's host-loss timeout plus 2 s (7 s by default) before bring-up, and with `host-loss-timeout "off"` a new host meets the old session. |
| K-954 | The STM32F4 does not measure its crystal; a wrong `hse-hz` shows only as a wrong tick rate. |
| K-74, K-76, K-120 | The H723 has no CAN device link, no eddy probe bus and no addressable-LED driver. |
| K-77 | A device has at most 4 heaters, 4 temperature sensors (thermistors and RTD converters), and 4 PWM outputs that its fans and single-colour LEDs share (`MAX_WIRE_HEATERS`, `MAX_WIRE_ADC`, `MAX_PWM_OUTPUTS`). |

**Host**

| issue | problem |
|---|---|
| K-374 | Rare races remain between shutdown and halt in `ks-printer`. |
| K-133 | The step limit is per motor. The firmware has no budget for all motors together in one tick. |
| K-33 | Virtual time cannot model a slow host, so the tests do not cover one. |

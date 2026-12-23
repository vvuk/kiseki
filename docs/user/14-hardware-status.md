# 14. Hardware status

Kiseki is young, and not every part of it has been used on a real
printer. This chapter says which parts have. Read it before you choose a
board, and before you rely on a feature that you cannot easily watch.

Everything this guide describes is built and runs on the simulator. Here,
*tested* means that it has also run on a real printer or board, and
*not tested* means that it has not yet.

## Printers

Two printers print with Kiseki.

| printer | boards | config |
|---|---|---|
| Sovol Zero | its own main board on USB; its toolhead board on CAN, through the main board | `configs/printers/sovol-zero.kdl` |
| Ender 3 | BTT SKR Mini E3 V3.0 and BTT Eddy USB, both on USB | `configs/printers/ender3-skr-mini-eddy.kdl` |

The Sovol Zero has printed a number of objects. The Ender 3 has printed
simple test objects. Both home Z with an eddy probe.

## Boards

| board | chip | state |
|---|---|---|
| BTT SKR Mini E3 V3.0 | STM32G0B1 | tested |
| BTT Eddy USB | RP2040 | tested; the current image, with the motion tick on the second core, not tested |
| Sovol Zero main board | STM32H750 | tested |
| Sovol Zero toolhead | STM32F103 | tested |
| BTT EBB36 CAN V1.2 | STM32G0B1 | not tested |
| BTT Manta M8P V2.0 | STM32H723 | not tested |
| BTT Octopus V1.1 | STM32H723 | not tested |
| BTT Octopus V1.1 | STM32F407, F446, F429 | not tested; F407 and F429 crystal unverified |
| Sovol SV06 ACE main board | GD32F425 | not tested |
| Sovol SV06 ACE toolhead | STM32F103CB | not tested |
| Sovol SV06 ACE built-in computer, for the bed's accelerometer on its SPI | Linux | not tested |
| BTT SKR Pico V1.0 | RP2040 | not tested |
| Sovol SV08 main board | STM32F103VE | not tested; firmware for all six motors, at most 2 steps per motion tick (20 000 steps/s) per motor with all six driven, 8 while the four Z run as a joined motor group (estimates) |
| Sovol SV08 toolhead | STM32F103CB | not tested; heater polarity, thermistor pull-up, crystal and driver values are placeholders: do not heat |
| Mellow Fly SHT36 V3, Plus, Max | RP2040 | not tested; without the accelerometer and the MAX31865, and on CAN without the RGB chain |

The firmware also builds for the STM32H743VI, for which there is no board
file yet. It has not been tested.

Seven notes on these boards:

* The Eddy USB has a thermistor beside its coil. It reads about 11 °C
  above room temperature, and the cause is not known. Do not use it.
* The Sovol Zero toolhead has little flash. An image with the eddy
  probe, the accelerometer and logging all turned on has no room for the
  extruder. The eddy probe and the accelerometer share hardware on this
  board and work one at a time.
* The Octopus V1.1 F407 and F429 board files assume the F446's 12 MHz
  crystal; no document for those variants confirms it, and the firmware
  does not measure it. A faster crystal than the board file says runs
  the chip beyond its rating. Check the crystal on the board before
  flashing.
* An Eddy USB flashed with an earlier Kiseki needs one more flash: its
  image's build hash changed when the RP2040 began to take the same
  build options as the STM32 boards. Until it is flashed again with
  `cargo fw build` and `cargo fw flash` from its printer config, the
  printer refuses it as "not built for this config".
* The SKR Pico has a board file and a printer config for the simulator.
  Its firmware drives the four motors and their drivers, the heaters,
  fans, thermistors, endstops and the RGB LED. None of it has run on the
  board yet. Flash it through the RP2040's ROM bootloader
  ([Flashing](05-flashing.md#rp2040-rom-bootloader)); the board needs
  the jumper JP3 fitted to run from USB power alone.
* The SV06 ACE has board files and a printer config for the simulator.
  Both images build; neither has run on hardware. The toolhead
  image is built for Katapult at 8 KiB and flashed through it over USB
  with `cargo fw flash`; neither has run on hardware.
* The Sovol SV08 boards and the Mellow Fly SHT36 V3 have board files,
  and no printer config. The SV08 toolhead's firmware builds, and
  its board file is not checked against the board: the heater's
  polarity, the thermistor's pull-up, the crystal, the bootloader
  offset and the driver's values are placeholders. Do not heat with it
  before those are measured: a wrong pull-up or an inverted heater
  output can overheat the hotend. The SV08 main board's firmware builds
  with all six motors and their drivers' wires, its step pins on four
  GPIO ports; its step-rate limit with all six driven is an estimate
  (above). The SHT36 V3's firmware builds for USB and CAN, with the extruder,
  the heater, the fans, the thermistors, the inputs, the RGB chain (USB
  only) and the eddy sensor of the Max; the RP2040 firmware has no SPI
  (the accelerometer, the MAX31865 of the Plus and Max).

## Features

### Links and flashing

| feature | state |
|---|---|
| USB | tested |
| CAN through a mainboard's CAN bridge | tested on the Sovol Zero |
| CAN through another adapter | not tested |
| CAN on an RP2040 board | not tested |
| UART to the printer's own Linux host (STM32F4 only) | not tested |
| flashing through Katapult over UART | not tested |
| flashing through Katapult over USB | tested |
| flashing through Katapult over CAN, a board already waiting in Katapult | tested |
| flashing through Katapult over CAN, the reset into Katapult from a running Kiseki image | not tested |
| moving a board that runs Klipper in one run | not tested |
| backing up a board's firmware through Katapult (`ks-fw backup`, and before a flash over other firmware), and restoring it (`ks-fw restore`), one board or every board of a printer | not tested |
| flashing an RP2040 through its ROM bootloader | tested |
| flashing with a debug probe | not tested |
| flashing every board of a printer in one run | not tested |
| images built on another machine | not tested |

### Motion

| feature | state |
|---|---|
| cartesian and CoreXY printers | tested |
| TMC2209 drivers | tested |
| TMC5160 drivers, soldered to the board | tested |
| TMC5160 and TMC2209 modules in driver sockets (Manta, Octopus) | not tested |
| `SET_TMC_FIELD` (driver bridges off while steps run) | not tested |
| Driver registers read or written by a program (`driver.reg.read`, `driver.reg.write`) | not tested |
| `burst` step output | tested |
| `precise-dma` step output | tested on the Sovol Zero |
| `precise-ring` step output | experimental; not tested with motors |
| motor groups (the Z motors on one step schedule; every step output) | not tested |
| `precise-pio` step output (RP2040) | not tested with motors: tested on the bare SKR Pico (exact halt on a fault, long step runs); its waveform and the printer image's first move not yet |
| input shaping, pressure advance | not tested |
| resonance measurement with an accelerometer | not tested |
| a plugin that records the accelerometer during its moves | not tested |

### Homing and levelling

| feature | state |
|---|---|
| homing on endstop switches | tested |
| Z homing with an eddy probe | tested |
| eddy probe calibration | tested |
| sensorless homing | not tested |
| homing `hop`, Z `xy-speed` | not tested |
| switch probe | not tested |
| Z homing and probing with a load cell | not tested |
| Z tilt | not tested |
| bed mesh | not tested |

### Heating

| feature | state |
|---|---|
| thermistors, heaters, bang-bang control | tested |
| fans, LEDs | tested |
| model-based control, `heater calibrate` | not tested |
| PID control, `heater calibrate --pid` | not tested |
| addressable LEDs | not tested |
| thermal faults | not tested |

About the last row: the firmware watches every
heater and turns it off when a sensor fails, a temperature leaves its
limits or the host goes silent
([Safety and limits](02-safety-and-limits.md)). These reactions run on
the simulator on every change to the code. Nobody has yet provoked one
on a real board, so stay near the printer while it runs.

### Programs

| feature | state |
|---|---|
| `ks-printer`: start-up, emergency stop, a lost link, reconnect, shutdown, the systemd unit | tested |
| printing: upload, print, pause, cancel | tested |
| `ks` and its console | tested |
| the web interface | tested in its earlier form; the current one is not yet |
| `ks-tui` | not tested |
| macros, excluding an object | not tested |
| `ks-moonraker` with Fluidd or Mainsail | not tested |
| `ks-gui`, the touchscreen interface: a framebuffer, a touch panel, the backlight, rotation, the service unit | tested on a 480 x 272 parallel RGB panel with a capacitive touch panel (a Sovol SV06 ACE's built-in computer): the picture turned 180 degrees with its touches, the two-tap stop, dimming and the backlight, a lost and regained daemon, the user unit; the system unit and its handling of the text console, a BGR panel and scrolling by finger not tested |
| `ks-device` | tested on the SKR, except `home`, `sync-toggle` and CAN |

Developers will find a finer breakdown in the developer guide's
[Status](../dev/12-status.md) chapter.

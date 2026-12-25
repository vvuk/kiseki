# 14e. Hardware status

This chapter gives the state of the boards and features that Kiseki
supports.

## Printers

Currently verified with:

| printer | boards | config |
|---|---|---|
| Sovol Zero | its own main board on USB; its toolhead board on CAN, through the main board | `configs/printers/sovol-zero.kdl` |
| Ender 3 | BTT SKR Mini E3 V3.0 and BTT Eddy USB, both on USB | `configs/printers/ender3-skr-mini-eddy.kdl` |
| Sovol SV06 ACE | main on UART, toolhead on USB, bed accelerometer on Linux host SPI | `configs/printers/sovol-sv06-ace.kdl` |


## Boards

| board | chip | state |
|---|---|---|
| BTT SKR Mini E3 V3.0 | STM32G0B1 | tested |
| Sovol Zero main board | STM32H750 | tested |
| Sovol Zero toolhead | STM32F103 | tested |
| BTT Manta M8P V2.0 | STM32H723 | tested |
| Sovol SV06 ACE main board | GD32F425 | tested |
| Sovol SV06 ACE toolhead | STM32F103CB | tested |
| Sovol SV06 ACE Linux SPI | Linux | tested |
| BTT EBB36 CAN V1.2 | STM32G0B1 | not tested |
| BTT Octopus V1.1 | STM32H723 | not tested |
| BTT Octopus V1.1 | STM32F407, F446, F429 | not tested; F407 and F429 crystal unverified |
| BTT SKR Pico V1.0 | RP2040 | not tested |
| Sovol SV08 main board | STM32F103VE | not tested |
| Sovol SV08 toolhead | STM32F103CB | not tested |
| Mellow Fly SHT36 V3, Plus, Max | RP2040 | not tested |

The firmware also builds for the STM32H743VI, for which there is no board
file yet.

## Features

### Links and flashing

| feature | state |
|---|---|
| USB | tested |
| CAN through a mainboard's CAN bridge | tested |
| CAN through another adapter | tested |
| CAN on an RP2040 board | not tested |
| UART to the printer's own Linux host (STM32F4 only) | tested |
| flashing through Katapult over UART | tested |
| flashing through Katapult over USB | tested |
| flashing through Katapult over CAN, a board already waiting in Katapult | tested |
| flashing through Katapult over CAN, the reset into Katapult from a running Kiseki image | tested |
| moving a board that runs Klipper in one run | tested |
| backing up a board's firmware through Katapult (`ks-fw backup`), and restoring it (`ks-fw restore`) | tested |
| flashing an RP2040 through its ROM bootloader | tested |
| flashing with a debug probe | tested |
| flashing every board of a printer in one run | tested |
| images built on another machine (remote-builder) | tested |

### Motion

| feature | state |
|---|---|
| cartesian and CoreXY printers | tested |
| TMC2209 drivers | tested |
| TMC5160 drivers, soldered to the board | tested |
| TMC5160 and TMC2209 modules in driver sockets (Manta, Octopus) | not tested |
| `SET_TMC_FIELD` (driver bridges off while steps run) | tested |
| Driver registers read or written by a program (`driver.reg.read`, `driver.reg.write`) | not tested |
| `burst` step output | tested |
| `precise-dma` step output | tested |
| `precise-ring` step output | experimental |
| motor groups (multiple motors with one step schedule) | tested |
| `precise-pio` step output (RP2040) | not tested, in development |
| input shaping, pressure advance | tested |
| resonance measurement with an accelerometer | tested |
| a plugin that records the accelerometer during its moves | not tested |

### Homing and levelling

| feature | state |
|---|---|
| homing on endstop switches | tested |
| Z homing with an eddy probe | tested |
| eddy probe calibration | tested |
| sensorless homing | tested |
| homing `hop`, Z `xy-speed` | tested |
| switch probe | tested |
| Z homing and probing with a load cell | tested |
| Z tilt | tested |
| bed mesh | tested |
| bed mesh scanned while moving (eddy probe) | tested |

### Heating

| feature | state |
|---|---|
| thermistors, heaters, bang-bang control | tested |
| fans, LEDs | tested |
| model-based control, `heater calibrate` | tested |
| PID control, `heater calibrate --pid` | tested |
| addressable LEDs | not tested |
| thermal faults | not tested |

Thermal faults are how the firmware protects a heater: it turns the
heater off when a sensor fails, a temperature leaves its limits or the
host goes silent ([Safety and limits](14a-safety-and-limits.md)).

### Programs

| feature | state |
|---|---|
| `ks-printer`: start-up, emergency stop, a lost link, reconnect, shutdown, the systemd unit | tested |
| printing: upload, print, pause, cancel | tested |
| `ks` and its console | tested |
| the web interface | tested |
| `ks-tui` | tested |
| macros, excluding an object | tested |
| `ks-moonraker` with Fluidd or Mainsail | experimental |
| `ks-gui` | tested (480 x 272) |
| `ks-device` | tested  |

Developers will find a finer breakdown in the developer guide's
[Status](../dev/12-status.md) chapter.

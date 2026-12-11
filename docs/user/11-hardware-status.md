# 11. Hardware status

Everything in this guide runs on the simulator. This chapter says what has
also run on real hardware, and what has not.

All hardware runs so far were on one machine: an Ender 3 with a BTT SKR
Mini E3 V3.0 on USB and a BTT Eddy USB probe on the toolhead, using
`configs/printers/ender3-skr-mini-eddy.kdl`. **Simple G-code files (a
square, a cube) have printed on it without issues.** Nothing larger has
been printed.

Each hardware test is recorded with its setup and result. The procedure is
in [`docs/hardware-test-queue.md`](../hardware-test-queue.md).

## Boards

| board | status |
|---|---|
| SKR Mini E3 V3.0 (STM32G0B1) | Runs: boot, USB, drivers, motion, heaters, inputs. |
| BTT Eddy USB (RP2040) | Runs: flashing, USB, sensor readings, Z homing. Its coil thermistor reads high (see [Thermal](#thermal)). |
| EBB36 CAN V1.2 (STM32G0B1) | Builds. **Never run.** |
| Octopus V1.1 H723 | Builds. **Never run.** |
| Manta M8P V2.0 (H723) | Builds. **Never run.** Katapult is installed on the test printer's board. |
| Sovol Zero main board (STM32H750) | Builds (USB link, optionally with the CAN bridge to the toolhead, hardware tests 347, 348 and 353). **Never run.** It cannot print with the Zero yet: `configs/printers/sovol-zero.kdl` brings the printer up and homes X and Y on the simulator, and homes Z on the toolhead's eddy probe (K-608; its reference clock and address are the probe software's defaults, unverified, and it has no calibration yet), and the extruder is configured (never run on hardware). Kiseki configures the X/Y TMC5160s over SPI and the Z TMC2209 on its own line, on the simulator only (hardware tests 339 to 341). |
| Sovol Zero toolhead (STM32F103, CAN) | Builds with its CAN link, heater, fans, thermistor, X endstop and the extruder, its TMC2209 on its own line PA12 (one timer re-synchronised on the line, K-639); no status LED is known. With both sensors and logging on the image has no room for the extruder (leave it unused there: `firmware { unused-motors "E"; }`). The LIS2DW12 accelerometer on SPI2 and the LDC1612 eddy probe on I2C2 are built too (declare `spi-bus` and `accelerometer`, `i2c-bus`); with both, one sensor works at a time: a resonance measurement is refused while the eddy probe is in use and eddy homing or probing while the accelerometer measures. **Never run.** |

## Firmware

| area | status |
|---|---|
| boot, USB, identify, clock synchronisation | Run on the SKR and the Eddy USB. |
| motion tick timing at 10 kHz | Measured on the SKR with a bench image, drivers off. The step limit of 12 per tick comes from these measurements. |
| precise-interrupt step output (experimental) | Measured on the SKR with drivers off. It has never driven a motor. |
| hardware watchdog | Armed and fed on the SKR during the heating runs. A hung SKR image has never been observed to reset; a hung RP2040 test image has. |
| fault reactions: host loss, overrun guard, heater deadlines, panic handling | **Not observed on a board.** |
| CAN | **Never run.** |
| addressable LEDs, socket drivers with their own UART line (H723) | **Never run.** |

## Flashing

| method | status |
|---|---|
| Katapult over USB (SKR) | Run. Refusals and an interrupted flash have not been tried. |
| RP2040 ROM (Eddy USB) | Run, both for a blank board in BOOTSEL and for a running board. |
| debug probe (`--flash-method probe-rs`) | **Never run** on hardware. |
| Katapult over CAN | **Never run.** |
| `--uf2-dir` | **Never run.** |

## Motion and homing

| area | status |
|---|---|
| TMC2209 setup over UART | Run on the SKR. |
| X and Y: moves, homing on switches | Run. |
| Z moves | Run. |
| extruder: direction, steps per mm, 100 mm of filament fed | Run. |
| G-code motion | Run: moves from the console and printed files with extrusion. |
| Z homing with the Eddy USB | Run, with an earlier stepped approach: 60 homings at 3 and 5 mm/s. The current continuous approach has not run on hardware. Overshoot and stop latency were not measured. |
| sensorless homing, Z tilt (switch or eddy probe), bed mesh, input shaping, pressure advance | **Never run.** Eddy Z tilt: simulator only (hardware tests 290, 291). Z tilt coarse steps: simulator only (hardware tests 313, 314). |
| CoreXY | **Never run.** |

## Thermal

| area | status |
|---|---|
| SKR thermistors | Read at room temperature. |
| Eddy USB coil thermistor | Reads about 11 °C above room temperature; the cause is not known. Do not use it for anything. |
| fans on hardware PWM | Run. The frequency was not measured. |
| heater output polarity | Checked by watching the temperature rise. |
| hotend held at 200 °C and bed at 60 °C, bang-bang control | Run, under supervision. |
| model-based control, `heater calibrate` | **Never run.** |
| over-temperature, sensor and stall faults | **Never triggered on a board.** |
| fans during a print, LEDs | Run. |

## Probe

| area | status |
|---|---|
| LDC1612 on the Eddy USB | Run. |
| eddy calibration (`eddy start`, `eddy accept`) | Run. |
| an LDC1612 wired to the mainboard's own I2C | **Never run.** |
| `force-move` | Run. |
| switch probe | **Never run.** |

## Host programs

| area | status |
|---|---|
| `kiseki-printer` on real devices (two devices in one config) | Run: bring-up, enable, home, moves, config reload, eddy calibration, Z homing. |
| emergency stop, a lost USB link, `reconnect`, shutdown, the systemd unit | Run. A stop during a move takes about 10 ms. A lost link faults within 0.3 s. The link was cut in software, not by pulling the cable, and no heater was configured. |
| print jobs: uploads, pause and cancel, console lines during a print, the web pages | Run. |
| `kiseki-cli`, its console and TUI | Run. |
| one-shot commands (`run`, `exec`, `check`) | Run. |
| the live G-code offset | Run. |
| `heater calibrate`, `probe-at`, device ownership locks | Simulator only. |
| macros, excluding an object | Simulator only. |
| `kiseki-device`: identify, clock, driver, motor, move, bench, bootloader | Run on the SKR. |
| `kiseki-device`: `stream`, `home`, `sync-toggle`, CAN | **Never run.** |

The developer guide's
[Where things stand](../dev/12-status.md) has the full account, with the
individual tests.

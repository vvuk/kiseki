# 11. Hardware status

Everything in this guide runs on the simulator. This chapter says what has
also run on real hardware, and what has not.

Two machines have run Kiseki:

* An Ender 3 with a BTT SKR Mini E3 V3.0 on USB and a BTT Eddy USB probe
  on the toolhead (`configs/printers/ender3-skr-mini-eddy.kdl`). Simple
  G-code files (a square, a cube) have printed on it without issues.
* A Sovol Zero (`configs/printers/sovol-zero.kdl`): the main board on USB,
  the toolhead on CAN through the main board's CAN bridge, Z homed on the
  toolhead's eddy probe. **It works fully and has printed several
  objects**, with both `burst` and `precise-dma` step output.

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
| Sovol Zero main board (STM32H750) | Runs and prints: USB, the CAN bridge to the toolhead, the X/Y TMC5160s over SPI and the Z TMC2209 on its own line, motion with `burst` or `precise-dma` step output. |
| Sovol SV06 ACE main board (GigaDevice GD32F425, UART) and toolhead (STM32F103xE, USB) | Board files and a printer config (`configs/printers/sovol-sv06-ace.kdl`) for the simulator only. **No firmware**: the F4 family, the UART host link and the F103's USB link and xE part are not built yet (K-62, K-904, K-905). |
| Sovol Zero toolhead (STM32F103, CAN) | Runs and prints: CAN link, heater, fans, thermistor, X endstop, the extruder and its TMC2209 on line PA12, the LDC1612 eddy probe (Z homing). No status LED is known. With both sensors and logging on, the image has no room for the extruder (leave it unused there: `firmware { unused-motors "E"; }`); the LIS2DW12 accelerometer and the eddy probe work one at a time. |

## Firmware

| area | status |
|---|---|
| boot, USB, identify, clock synchronisation | Run on the SKR, the Eddy USB and the Sovol Zero. |
| motion tick timing at 10 kHz | Measured on the SKR with a bench image, drivers off. The step limit of 12 per tick comes from these measurements. |
| precise-interrupt step output (experimental) | Measured on the SKR with drivers off. It has never driven a motor. |
| precise-ring step output (experimental) | Builds for the SKR, the EBB36, the Sovol Zero's main board and the Octopus H723. It has never run on hardware. |
| motor groups (the Z motors on one step schedule; precise-ring only, experimental) | Built and simulated. **Never run on hardware** (hwtests 408 to 415). |
| precise-dma step output (STM32H7) | Runs and prints on the Sovol Zero's main board (H750), which uses it by default; pulse widths, timing, exact counts, the dead-man gate and stops also measured on a bench (hardware tests 374 to 376, 380). The Octopus H723 image has never run. |
| hardware watchdog | Armed and fed on the SKR during the heating runs. A hung SKR image has never been observed to reset; a hung RP2040 test image has. |
| fault reactions: host loss, overrun guard, heater deadlines, panic handling | **Not observed on a board.** |
| CAN | Runs on the Sovol Zero: the main board's CAN bridge and the toolhead. Never run on the EBB36 or with another CAN interface. |
| addressable LEDs, socket drivers with their own UART line (H723) | **Never run.** |

## Flashing

| method | status |
|---|---|
| Katapult over USB (SKR) | Run. Refusals and an interrupted flash have not been tried. |
| Katapult over USB (Sovol Zero main board, H750) | Run: from the stock firmware's Katapult wait, from the running image, and from the CAN bridge image (hardware tests 324, 325 and 348). |
| RP2040 ROM (Eddy USB) | Run, both for a blank board in BOOTSEL and for a running board. |
| debug probe (`--flash-method probe-rs`) | **Never run** on hardware. |
| Katapult over CAN | Run on the Sovol Zero toolhead through the main board's CAN bridge, with the toolhead waiting in Katapult (`--katapult-uuid`; hardware test 348). Entry from the running image through the flash tool itself: hardware test 335, open. |
| `--uf2-dir` | **Never run.** |
| images built on another machine (remote builder, through the daemon, by zip) | **Never run** with a real printer (hardware tests 400, 401 and 416). |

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
| CoreXY | Run on the Sovol Zero (roles and directions, hardware test 359; printing). Sensorless homing on CoreXY never run. |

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
| `ks-printer` on real devices (two devices in one config) | Run: bring-up, enable, home, moves, config reload, eddy calibration, Z homing. |
| emergency stop, a lost USB link, `reconnect`, shutdown, the systemd unit | Run. A stop during a move takes about 10 ms. A lost link faults within 0.3 s. The link was cut in software, not by pulling the cable, and no heater was configured. |
| print jobs: uploads, pause and cancel, console lines during a print, the web pages | Run. |
| `ks`, its console and TUI | Run. |
| one-shot commands (`run`, `exec`, `check`) | Run. |
| the live G-code offset | Run. |
| `heater calibrate`, `probe-at`, device ownership locks | Simulator only. |
| macros, excluding an object | Simulator only. |
| `ks-device`: identify, clock, driver, motor, move, bench, bootloader | Run on the SKR. |
| `ks-device`: `home`, `sync-toggle`, CAN | **Never run.** |

The developer guide's
[Where things stand](../dev/12-status.md) has the full account, with the
individual tests.

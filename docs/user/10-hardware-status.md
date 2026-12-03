# 10. Hardware status

What has run on real hardware, and what has not. Everything in this guide
runs on the simulator; this page is the only place that says what has
also run on a board. Each hardware test is a bean titled `hwtest NNN: ...`
(`beans list -S hwtest`); a completed one records what was observed.
Setup and procedure: [`docs/hardware-test-queue.md`](../hardware-test-queue.md).

All hardware runs so far are on one machine: an Ender 3 with a BTT SKR Mini
E3 V3.0 over USB, in sessions on 2026-11-30 and 2026-12-02, later with a
BTT Eddy USB mounted on the toolhead
(`configs/printers/ender3-hwtest.kdl`, `ender3-heat-hwtest.kdl`,
`ender3-eddy-usb-hwtest.kdl`). **Nothing has been printed.**

## Boards

| board | status |
|---|---|
| SKR Mini E3 V3.0 (STM32G0B1) | runs: boot, USB, identify, clock exchange, drivers, motion, thermal, inputs |
| BTT Eddy USB (RP2040) | runs: flashed, USB, LDC1612 read at 100 and 400 kHz, coil thermistor, Z homing through the host relay |
| EBB36 CAN V1.2 (STM32G0B1, CAN) | builds; **never run** |
| Octopus V1.1 H723 | builds; **never run** |

## Firmware

| area | status |
|---|---|
| boot, USB CDC-ACM, identify, clock sync | run (SKR, Eddy USB) |
| motion tick cost at 10 kHz, burst step output | measured on the SKR with a bench image, drivers off; the step limit 12 comes from those measurements. The reversal case of the two-burst rule was not exercised |
| timed step output (experimental) | measured on the SKR, drivers off; never drove a motor |
| hardware watchdog | runs; it does not survive the reset into Katapult, so Katapult still flashes. The build default is not yet switched to on |
| fault reactions (host loss, overrun guard, deadlines, panic handlers) | **not observed on a board** |
| CAN | **never run** |
| addressable LEDs, software-UART socket drivers (H723) | **never run** |

## Flashing

| method | status |
|---|---|
| `--flash` Katapult over USB (SKR) | run: several flashes, each back with the expected build hash |
| `--flash` RP2040 ROM (Eddy USB) | run: a blank board from BOOTSEL (`--usb-path`), and a running board through its reboot request |
| `--flash` probe-rs | **never run** on hardware (simulated only) |
| `--flash` Katapult over CAN | **never run** |
| `--uf2-dir` | **never run** |
| Katapult's own flashtool, debug probe by hand | run on the SKR |

## Motion and homing

| area | status |
|---|---|
| TMC2209 setup over UART and read-back | run (SKR) |
| X, Y moved, homed on switches; endstops read | run |
| Z moved, through the daemon | run |
| extruder: direction and steps per mm, 100 mm of filament fed | run |
| G-code motion | run: an XY square, moves through the daemon; no extrusion while moving |
| Z homing by the Eddy USB probe through the host relay | run: 60 homings in a row without a fault |
| sensorless homing, Z tilt, bed mesh, input shaping, pressure advance | **never run** |
| CoreXY | **never run** |

## Thermal

| area | status |
|---|---|
| thermistors read | run (both SKR thermistors, the Eddy USB coil) |
| fans on hardware PWM | run (by ear); frequency not measured |
| heater output polarity | checked with a multimeter |
| hotend held at 200 °C, bed at 60 °C, bang-bang | run, watched by hand at the power switch |
| model controller, `heater calibrate` | **never run** |
| over-temperature, sensor and stall faults | **never triggered on a board** |
| fans bound to motors or temperatures, LEDs | **never run** |

## Probe

| area | status |
|---|---|
| LDC1612 on the Eddy USB: chip id, readings | run |
| eddy calibration through the daemon (`eddy start`/`accept`) | run |
| Z homing by probe | run (Eddy USB). An LDC1612 wired to the SKR's own I2C has **never run** |
| `force-move` | **not yet run**: it replaced the earlier jog after the hardware session |
| switch probe | **never run** |

## Host programs

| area | status |
|---|---|
| `kiseki-printer` daemon on real devices (two devices, one config) | run: bring-up, enable, home, moves, config reload, eddy calibration, Z homing (then still named `kiseki-daemon`) |
| `kiseki-printer` one-shot commands (`run`, `exec`, `check`) | simulator only |
| `kiseki-cli` client commands and `console` | simulator only in their current form |
| uploads, job journal, console lines during a print, `heater calibrate`, `probe-at` | simulator only |
| device ownership locks | simulator and ptys only |
| web pages `#/control`, `#/calibration` | simulator only |
| `kiseki-device` identify, clock, driver, motor, move, bench, bootloader | run on the SKR |
| `kiseki-device` `stream`, `home`, `sync-toggle`, CAN | **never run** |

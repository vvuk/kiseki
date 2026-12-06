# 10. Hardware status

What has run on real hardware, and what has not. Everything in this guide
runs on the simulator; this page is the only place that says what has
also run on a board. Each hardware test is a bean titled `hwtest NNN: ...`
(`beans list -S hwtest`); a bean with a `Result` section records what was
observed, and what was not done.
Setup and procedure: [`docs/hardware-test-queue.md`](../hardware-test-queue.md).

All hardware runs so far are on one machine: an Ender 3 with a BTT SKR Mini
E3 V3.0 over USB, in sessions on 2026-11-30, 2026-12-02 and 2026-12-03, later with a
BTT Eddy USB mounted on the toolhead
(then `ender3-hwtest.kdl`, `ender3-heat-hwtest.kdl`,
`ender3-eddy-usb-hwtest.kdl`; merged on 2026-12-03 into
`configs/printers/ender3-skr-mini-eddy.kdl`). **Simple G-code files (a square, a cube) have printed on it without issues.** Nothing larger has been printed yet.

## Boards

| board | status |
|---|---|
| SKR Mini E3 V3.0 (STM32G0B1) | runs: boot, USB, identify, clock exchange, drivers, motion, thermal, inputs |
| BTT Eddy USB (RP2040) | runs: flashed, USB, LDC1612 read at 100 and 400 kHz, Z homing through the host relay; the coil thermistor reads high (below) |
| EBB36 CAN V1.2 (STM32G0B1, CAN) | builds; **never run** |
| Octopus V1.1 H723 | builds; **never run** |
| Manta M8P V2.0 (H723, the Trident's main board) | the image builds (thermistors on ADC1, ksk-eipv) and has never run (thermistor readings: hwtest 272); Katapult is installed on the Trident's board (hwtest 268) |

## Firmware

| area | status |
|---|---|
| boot, USB CDC-ACM, identify, clock sync | run (SKR, Eddy USB) |
| motion tick cost at 10 kHz, burst step output | measured on the SKR with a bench image, drivers off; the step limit 12 comes from those measurements. The reversal case of the two-burst rule was not exercised |
| timed step output (experimental) | measured on the SKR, drivers off; never drove a motor |
| hardware watchdog | armed and fed on the SKR in the heating runs; it does not survive the reset into Katapult, so Katapult still flashes; every image now has it on (the EBB36 and the Octopus H723 are not measured; the H723 reference manual does not settle it). A hung SKR image was never seen to reset; a hung RP2040 test image was |
| fault reactions (host loss, overrun guard, deadlines, panic handlers) | **not observed on a board** |
| CAN | **never run** |
| addressable LEDs, software-UART socket drivers (H723) | **never run** |

## Flashing

| method | status |
|---|---|
| `--flash` Katapult over USB (SKR) | run: four flashes, each back under its id with the expected build hash. The first run needed `--port` and `--yes`: the 1200-baud touch reported failure although the board was in Katapult (fixed since, checked only against a simulated environment, hardware re-check owed). Refusals and an interrupted flash not run |
| `--flash` RP2040 ROM (Eddy USB) | run: a blank board from BOOTSEL (`--usb-path`), and a running board through its reboot request |
| `--flash` probe-rs | **never run** on hardware (simulated only) |
| `--flash` Katapult over CAN | **never run** |
| `--uf2-dir` | **never run** |
| debug probe by hand (`probe-rs attach`) | used in the bench runs on the SKR |
| Katapult's own flashtool, the round trip through Klipper | no result recorded |

## Motion and homing

| area | status |
|---|---|
| TMC2209 setup over UART and read-back | run (SKR) |
| X, Y moved, homed on switches; endstops read | run |
| Z moved, through the daemon | run |
| extruder: direction and steps per mm, 100 mm of filament fed | run |
| G-code motion | run: an XY square, moves through the daemon, and printed files (a square, a cube) with extrusion |
| Z homing by the Eddy USB probe through the host relay | run through the daemon (then `kiseki-daemon`), with the earlier stepped approach: 60 homings (40 at 3 mm/s, 20 at 5 mm/s) after two fixes; before them 3 of 25 faulted (a clock-model limit, a trigger between two disarms). The continuous approach of [page 6](06-running-a-print.md) has not run on hardware. No overshoot or stop-latency figures |
| sensorless homing, Z tilt, bed mesh, input shaping, pressure advance | **never run** |
| CoreXY | **never run** |

## Thermal

| area | status |
|---|---|
| SKR thermistors read | run, at room temperature |
| Eddy USB coil thermistor | reads about 11 °C above room temperature; cause open (self-heating or another pull-up than 4.7 kOhm). Do not use it for anything |
| fans on hardware PWM | run (by ear); frequency not measured |
| heater output polarity | checked by watching the temperature rise (no meter); the bed output only through its heat-up run |
| hotend held at 200 °C, bed at 60 °C, bang-bang | run, watched by hand at the power switch |
| model controller, `heater calibrate` | **never run** |
| over-temperature, sensor and stall faults | **never triggered on a board** |
| fans during a print (`M106`, bound fans), LEDs | run; no measurements recorded |

## Probe

| area | status |
|---|---|
| LDC1612 on the Eddy USB: chip id, readings | run |
| eddy calibration through the daemon (`eddy start`/`accept`) | run |
| Z homing by probe | run (Eddy USB). An LDC1612 wired to the SKR's own I2C has **never run** |
| `force-move` | run |
| switch probe | **never run** |

## Host programs

| area | status |
|---|---|
| `kiseki-printer` daemon on real devices (two devices, one config) | run: bring-up, enable, home, moves, config reload, eddy calibration, Z homing (then still named `kiseki-daemon`) |
| daemon emergency stop, lost USB link and `reconnect`, shutdown and kill, the systemd user unit | run on 2026-12-03: a stop during a move takes about 10 ms and leaves the motors enabled; a lost link faults within 0.3 s and the board releases its motors by itself; a killed daemon's board releases them after 5 s; a stop stays latched across a restart. The link was cut in software, not by pulling the cable, and no heater was configured |
| print jobs through the daemon (uploads, files, job journal, pause and cancel, console lines during a print, the web pages) | run; the individual tests are not recorded yet |
| `kiseki-cli` client commands, `console` and `tui` | run |
| `kiseki-printer` one-shot commands (`run`, `exec`, `check`) | run |
| live G-code offset (`SET_GCODE_OFFSET`, `kiseki-cli offset`, web Z buttons) | run |
| `heater calibrate`, `probe-at`, device ownership locks | simulator only |
| `kiseki-device` identify, clock, driver, motor, move, bench, bootloader | run on the SKR |
| `kiseki-device` `stream`, `home`, `sync-toggle`, CAN | **never run** |

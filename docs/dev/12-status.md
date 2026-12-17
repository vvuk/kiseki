# 12. Where things stand

This chapter says what has run on real hardware, what has run only on the
simulator, and which problems are known. Its sources are the hardware test
beans (`beans list -S hwtest`), the other beans and the code. The numbers
in the "queue entry" columns are hwtest numbers. Decisions are in
[`docs/decisions.md`](../decisions.md).

## The short version

**On the simulator** a whole printer runs end to end:

* bring-up from a config, and homing with switches, sensorless and with
  the eddy probe,
* continuous motion with lookahead, input shaping and pressure advance,
* heated print jobs with pause and cancel, Z tilt (switch or eddy probe) and bed mesh,
* G-code macros, including the pressure-advance, ringing and shaper
  test towers, arcs, firmware retraction and excluding an object,
* the daemon with its one-shot modes, `ks`, the console, the TUI
  and the web pages,
* a Moonraker-compatible API (`ks-moonraker`) for the Klipper web front
  ends, driven as a front end drives it (never with a real front end),
* telemetry and the monitor,
* the firmware build and flash tool, against simulated bootloaders.

**On hardware** Kiseki has run on two printers: a Sovol Zero (H750 main
board on USB as the CAN bridge, F103 toolhead on CAN, eddy Z homing) that
has printed several objects
([hardware status](../user/11-hardware-status.md)), and an Ender 3 with
an SKR Mini E3 V3.0 and a BTT Eddy USB (RP2040), both on USB, in
sessions from 2026-11-30 to 2026-12-03 (config:
`configs/printers/ender3-skr-mini-eddy.kdl`). On the Ender 3:

* Motion: the TMC2209s over UART, X and Y moved and homed on switches, Z
  moved, the extruder fed 100 mm of filament accurately.
* Heat: the hotend held at 200 °C and the bed at 60 °C with bang-bang
  control; fans on hardware PWM.
* Probe: the eddy probe calibrated, and Z homed by it through the host
  relay, 60 times out of 60 after two fixes.
* Flashing: Kiseki's Katapult client flashed the SKR, and its RP2040 ROM
  client the Eddy USB.
* Daemon: emergency stop, link loss and reconnect, shutdown and kill, and
  the systemd unit.
* **Simple G-code files (a square, a cube) have printed without issues**
  as daemon print jobs.

The EBB36 (CAN), Octopus H723 and Manta M8P images build and have never
run. The Sovol SV06 ACE (K-903; GD32F425 main board on a UART, STM32F103xE
toolhead on USB) has board files and a printer config,
`configs/printers/sovol-sv06-ace.kdl`, that run on the simulator only
(sensorless X/Y homing, Z on the toolhead's probe trigger, two Z motors);
`cargo fw` refuses both chips until the F4 family (K-62), the UART host
link (K-904) and the F103's USB link and xE part (K-905) are built. The Sovol Zero main board (STM32H750) image runs, the CAN bridge
included (hardware tests 324, 325, 348 and 353). The STM32F103 family
(the Sovol Zero toolhead, CAN through the bxCAN) builds since ksk-ve3r
and runs on the toolhead (hardware tests 335 and 348); its board file has the CAN link, SPI2 and I2C2, the extruder stepper
with its TMC2209, the heater, thermistor, fans, X endstop and the LIS2DW's
chip select (from the stock setup, ksk-fxtx). The image drives the heater
and fans and reads the thermistor and endstop, and since K-639 the extruder
with its TMC2209 on the PA12 line (TIM1 and DMA1 channels 2/6, the
receiver re-synchronised on TIM1_ETR; host-tested decoder, not run on
hardware). The Zero's printer config
(`configs/printers/sovol-zero.kdl`, the owner's `configs/machines/crankyfrank.kdl`;
K-601) brings both boards up through the main board's bridge and homes X and Y on the
simulator; the F103 image reads the toolhead's eddy probe on I2C2 since
K-553 (its DMA shared with the LIS2DW12, one sensor at a time), and the
Zero's config has the eddy probe and Z homing on it (K-608: coil at
55.2 74.25, nozzle at the bed centre; reference clock and address
UNVERIFIED, hardware tests 360 to 362; simulator only, no calibration
file, no bed mesh), and the extruder (K-639: stock rotation distance,
current and pressure advance; LOAD_FILAMENT and UNLOAD_FILAMENT run on
the simulator; DIR and rotation distance UNVERIFIED). F1 images can also carry a USB link
instead of CAN (ksk-pirk), built for a fixture board only (no F103 USB board yet).

## What has run on hardware

Each hwtest bean records what was observed in its "Result" paragraphs. The
bench measurements ran with the drivers held off. The other rows ran with
normal images in the Ender 3.

| what | evidence | queue entry |
|---|---|---|
| flashing through Katapult with its flashtool, from a `.bin` | done; the first image flashed this way did not enumerate (below) | 17; bean ksk-sta8 |
| boot, USB enumeration, `identify`, clock exchange | observed on several builds; USB up 0.56 s after boot in one log | 148, 155, 165 |
| defmt log over a debug probe | observed | 153 |
| interrupt priority read-back at boot | boot log line as expected | 155 |
| idle motion tick cost | typical 52 device ticks of a 400-tick period, maximum 204, host silent | 158 |
| motion tick cost with motors streaming, **bench image, drivers held off** | one motor: typical about 100 to 105 ticks; four motors replaying a print: typical 176 to 187, maximum 528 to 730, some ticks over the period | 163, 164, 167 |
| streams stay bit-exact over USB | bench profiles a, b and d end with final positions bit-exact and no reply lost | 164, 167 |
| tick code from SRAM | image boots and identifies; one moving motor's tick is typically 98 ticks from SRAM against 124 from flash | 163, 165 |
| step rate at 20 kHz, **bench image, drivers held off** | one motor clean to 14 steps/tick, two 7, three 2, four none: led to the 10 kHz G0 burst tick; at 10 kHz four motors reversing lost ticks at 14 (#186), fixed by the two-bursts-per-tick rule (ksk-dphk) | 73, 186 |
| step rate at 10 kHz with two bursts per tick, **bench, drivers held off** | four reversing motors at 12 and 14 steps/tick: no tick lost, bit-exact; sweep to 25 clean; no run produced a two-sample tick, so the two-burst path and the reversal-tick term (limit 12) are untested; cost model term not refitted | 188, 189 |
| timed step output, **bench, drivers held off** | measured with the analyser mirror pins | 171, 172 |
| identify and clock against `ender3-hwtest.kdl` | identify and hashes accepted; clock rate runs disagree by more than a few ppm (ksk-l02j) | 5, 7 |
| fans FAN0 and FAN2 on hardware PWM | 25, 50, 100 % and off by ear; audible warble at 100 Hz (ksk-vr0m); frequency not measured | 175 |
| thermistors (as `temperature-sensor`, no heater) | 21.3 and 21.6 °C, noise within ±0.3 °C, agrees with a room thermometer | 51 |
| TMC2209 over UART | all four addressed, register read-back, current setup and rounding as computed | 27, 29, 30 |
| motors enabled and holding | X, Y, Z, E energise together and hold; bring-up from the config | 36, 37 |
| X and Y moved | 5 mm each way, bit-exact, directions found (both inverted on this Ender) | 31 |
| endstops and homing | X/Y endstops read; `home x`, `home y` once each, overshoot 0 (repeatability not done) | 36, 39 |
| G-code motion | a 40 mm XY square at F1200 from G-code in one `machine` session, no fault | 62 |
| host loss with the heater at 200 °C (`kill -KILL` only) | HostLost held and cleared at the next bring-up, 0.36 s; the 2 s deadline not measured | 54 |
| watchdog and Katapult | the IWDG does not survive the reset into Katapult on the G0 (every image has the watchdog on since 2026-12-03, ksk-6yzp; EBB36 #88 and H723 #110 not measured); the SKR flashed four times with Kiseki's own Katapult client | 45 |
| heaters | outputs switch the right heaters; hotend to 200 °C in about 100 s and held 196.5 to 201.1 °C on bang-bang; bed to 60 °C, held 59.0 to 61.4 °C; heat-break fan forced on above 50 °C | 52, 55 |
| extruder | direction found (inverted), 100 mm fed measured exact at rotation distance 33.5 (hot, guard on) | 63 |
| Z | direction found, moved and held; brought to the bed by hand jogs through the daemon (since replaced by force-move) | 191, 193 |
| Eddy USB (RP2040) | LDC1612 ids read on GPIO20/GPIO21, external I2C pull-ups present, about 250 readings per second; brought up with the SKR from one config | 213, 214, 217 |
| RP2040 ROM flash through `cargo fw flash` | from BOOTSEL and through the running image's reboot request: 408 pages written and read back, came back under its id | 233, 234 |
| eddy calibration and Z homing by the probe through the host relay | 51-point calibration through the daemon, fit RMS 0.0025 mm; homing with the stepped approach (the continuous approach of ksk-k3gr is simulator only) 40 of 40 at 3 mm/s and 20 of 20 at 5 mm/s after the per-device clock limit and the at-rest stop fix (ksk-94fx); no latency or overshoot figures | 96, 216 |
| the daemon against real devices | enable, home X/Y, X/Y and Z moves from console G-code | 197 |
| the daemon: bring-up and an absent device | idle 0.45 s after start with both devices; an absent device (a wrong id in the config, not a pulled cable) leaves `no-device` with one logged error | 196 |
| the daemon: emergency stop | `ks estop` during a move: about 10.5 ms for the whole client call, 3 ms from request to fault in the event log; the toolhead stopped where it was, motors kept enabled; latched until recover | 198 |
| the daemon: USB link lost (unbind, not a pulled cable) | faulted 0.27 s after the loss when idle, 0.03 s mid-move; motion stopped at the loss; the board released its motors by itself (HostLost); `reconnect` back to idle in 0.39 s | 199 |
| the daemon: shutdown and kill | SIGTERM: exit in 0.1 s, motors released; SIGKILL: the board released its motors between 4.8 and 5.1 s; an emergency stop stays latched across a restart; the heater part not run | 200 |
| the daemon as a systemd user unit | idle after start, stop in 0.15 s with drivers released and the socket removed | 201 |
| printing | simple G-code files (a square, a cube) printed without issues as daemon print jobs: heated, extruding while moving, fans (`M106`, bound fans) and LEDs on; uploads, files, the job journal, console lines during a print and the web pages in use. Reported by the user; the individual tests carry no recorded results yet | 62 to 68, 179 to 181, 225, 226 |
| host programs on the printer | `ks` client commands, `console` and `tui`; `ks-printer` one-shot `run`, `exec`, `check`; the live G-code offset; force-move. Reported by the user; no results recorded yet | 240, 251 to 255 |

## What has not run on hardware

Everything else. In particular:

| area | state | queue entries |
|---|---|---|
| STEP, DIR and ENABLE signals on an analyser | not run | 13 to 15, 38 |
| homing repeatability, switch-probe Z homing, driver bus under load | not run | 23 to 25, 32 to 35, 39 |
| host-loss release, signals, watchdog on a running image | not run (54 partly, above) | 40 to 44, 46 |
| heater control loops other than bang-bang, runaway detection, thermal faults on purpose | not run (54 partly: see the host-loss row above) | 53, 54, 56 to 61 |
| builtin heater commands: named set, range wait, all-off, aborted wait | not run | 259 to 261 |
| EBB36: boot, CAN link, discovery, Katapult over CAN | not run | 75 to 89 |
| chip-suffixed device ids (one image for identical boards, ksk-mxnz): both Trident EBB36 toolheads flashed with one image, each back as `trident-ebb36-<suffix>`; simulator only so far | not run | 274 |
| eddy probe on the SKR's or EBB36's own I2C, rapid scan, bed mesh by the probe | not run (97 partly: probe-reading scatter after 66 homings by the probe's own reading only, no gauge) | 90 to 95, 97 to 105 |
| `probe-at` with the eddy probe (one bed measurement for both probe kinds, ksk-owpg; simulator only) | not run | 289 |
| Z tilt with the eddy probe as the Z endstop (stationary readings at the probing `scan-height`, re-homing with Z homed and its reference shifted by the predicted bed shift, ksk-61mc; simulator only, `configs/sim/trident-eddy.kdl`; no three-Z printer with an eddy coil on the bench) | not run | 290, 291 |
| Z tilt coarse steps (a need over `max-correction` within `max-total-correction` and `max-skew`: steps parked over the pivots' centre, the prediction check, the hand-over re-homing, ksk-kejx; simulator only): on the Trident with the switch probe, and with the pivots deliberately swapped | not run | 313, 314 |
| eddy travel guard (guarded X/Y travel of every eddy bed measurement, ksk-3mdo; the Z descent and eddy Z homing's move to `xy-position`, ksk-hmok; Z tilt's racking clearance dropped where the guard covers it, ksk-ipvt; simulator only): the stop on the Ender (incl. a bed sloped toward the nozzle's side at the 2.5 % default), abrupt stops at speed keeping steps (the keep-homed speed), readings while moving, the relay over CAN, the descent and homing-move stops, eddy Z tilt below the old clearance on a three-Z printer | not run | 292 to 295, 299, 300 |
| Octopus H723: everything (socket lines timed by DMA, reads during motion: 283, 284; 124, 129, 131 scrapped by that change) | not run | 74, 106 to 131, 283, 284 |
| Manta M8P V2.0 (the Trident's main board): board facts before power-up, first boot, socket lines on every socket and reads during motion (285) | not run; the image builds (H723 thermistors on ADC1, ksk-eipv; readings: hwtest 272) | 270, 271, 272, 285 |
| Sovol Zero main board (STM32H750, ksk-dobv): the way back to the stock firmware first, first boot from Katapult at 0x0802_0000, USB enumeration on OTG_FS and the Katapult request slot, crystal and clock tree, flash past 0x0804_0000, thermistors on ADC1 | not run; the image builds (USB link, optionally with the CAN bridge, ksk-px0s) | 323 to 328 |
| Sovol Zero main board drivers (ksk-on50): the Z TMC2209 on its own line PA6 (the H750's DMA-timed line, the board's address 3 and 0.150 Ohm), the X/Y TMC5160s on the bit-banged SPI beside it in one driver task (`drivers.rs` since ksk-0dnm) | not run; both images build (without and with the `DRV-SPI` bus) | 339 to 341 |
| TMC5160 over SPI (ksk-fu66, ksk-4jik): bit-banged SPI to a socket module (Manta), hardware SPI1 (Octopus), the current on a motor, the setup failure path; the Octopus and Manta images build with the driver SPI bus (built in only when the printer config declares an `spi-bus` on the device: `spi-bus` build option; a TMC5160 with no declared bus is a config error); the Manta's and Octopus's board hashes changed (sockets name their SPI bus) | not run | 329 to 332 |
| Sovol Zero toolhead (STM32F103, ksk-ve3r): the part number (read as an xB, 128 KiB / 20 KiB, through Katapult over CAN, K-549; package marking and DEV_ID not read), 72 MHz clocks and the cascaded TIM2/TIM3 device tick, the bxCAN link at 1 Mbit/s and Katapult over CAN, the thermistor ADC, IWDG and reset cause, safe pins | not run; the image drives the extruder, its TMC2209 on the PA12 line (K-639, built and host-tested); no status LED known | 333 to 338, 345 (X endstop) |
| STM32F103 USB link (ksk-pirk): CDC-ACM on the F103's USB device, exclusive with CAN (shared packet SRAM; refused by the config, build.rs and a compile_error), not started on the 64 MHz fallback clock, D+ detach pulse for a fixed pull-up, Katapult over USB; the F1 hardware SPI pin table and SWD check over bus pins (ksk-nadl) | not run; builds only, for a fixture board (no F103 USB board yet) | 343, 344 |
| Declared buses (ksk-kery, user decision 2026-12-08): a device image opens an I2C or SPI bus only when the printer config declares it (`i2c-bus`, `spi-bus`), each declaration its own build option (`i2c-bus`, `spi-bus`; `eddy-probe` removed; the accelerometer task only with `accelerometer`, from the `accelerometer` node; any board SPI bus may be declared and is opened even if unused); the eddy probe (a board probe by `from=` too) and the accelerometer name their declared bus with `bus=`; `cargo fw` refuses a TMC5160 without its declared bus, as the host does; the STM32G0 and RP2040 images without a declaration have no I2C bus (no more "board's first `i2c-bus`" default); build hashes of every G0 and RP2040 image changed (option text), board hashes did not | builds and simulator; on hardware only which option opens the bus changed (same peripherals, pins and code once open) | none new |
| Trident host (Raspberry Pi CM5): host programs cross-built for aarch64 and deployed by `scripts/deploy.sh`; `--help` runs there, nothing has talked to a board from it | not run | 267 |
| release package (`scripts/build-release-package.sh`, K-722): unpacking it on the printer's computer, its programs running there, `ks-fw` building firmware there from the packaged (vendored) source without network; its programs search the package's `configs/` and `configs/boards/` last, `install.sh` writes an empty `~/.config/kiseki/printer.kdl` and offers the Rust toolchain (K-883; tested with a fake package, fake systemctl and fake rustup) | not run; on the build machine a host `ks-fw` in an unpacked aarch64 package built the Ender's images offline | 389 |
| two-device printers, sensorless homing (with its homing current: 275; without a motor release: 298; the device's driver gate on an enabled motor: 297; the `STALLGUARD_TUNE` threshold helper on a shared driver UART: 281, on the Trident's socket-line modules: 286), Z tilt, bed mesh (adaptive: 278, 279) | not run | 132 to 147, 275, 278, 279, 281, 286, 296, 297 |
| clock model on the Trident host (ksk-23tv): fit over the lowest-RTT samples, every sample instant dithered by 0 to 1 ms (also the queue's samples during a print), gap and wander terms, break test; the old model's 0.65 to 1.1 ms figure refused every enable there (blocking 137, 138, 275) | not run; replayed on traces recorded on the Trident (at most 266 / 326 µs, limit 350) and simulated on a 1 ms frame-locked link, idle and printing | 280 |
| input shaping, pressure advance (also changed inside a run) | not run | 176 to 178, 257 |
| Eddy USB: the remaining checks (probe-board `eddy-probe from=`, bus settings at run time, `--uf2-dir`) | not run | 190, 192, 194, 195, 235, 245, 246 |
| host daemon against real devices: a pulled cable and the retry after plugging in, reload, a daemon killed mid-print, eddy calibration session rules, `heater calibrate` | not run | 220, 221, 225, 241 to 244, 252 |
| device ownership locks, host liveness, bring-up refusal making boards safe | not run | 224, 227, 228 |
| the monitor's feed in the daemon while printing on the Pi: 8 pages, zoom-outs, idle, a vanished phone's place freed, resident size (K-668; simulator and loopback tests only) | not run | 382 |
| `cargo fw flash`: probe-rs, Katapult over USB and CAN (the Katapult client itself flashed the SKR in test 45) | not run | 229 to 232, 236 to 238 |
| a mainboard as the CAN adapter (ksk-pg52): host and config side (ksk-pa3a): `bridge "can"`, the `-if01` tty, the bridged interface's wait and its ownership check by USB strings, the toolhead's link lost when the interface vanishes; simulator and fake-sysfs tests. The H723 bridge firmware (ksk-dkgu): `can-bridge`, gs_usb at interface 0 with 1d50:606f, own FDCAN1 driver and interrupt, the OS's bit timing at MODE start; built, its protocol and register logic host-tested. The same bridge on the Sovol Zero's STM32H750 (ksk-px0s, FDCAN1 on PB8/PB9; facts checked against RM0433) | built, not run on hardware | 322, 316, 317, 318, 319, 320, 321; H750: 343, 344, 345 |
| `cargo fw flash --elf`: a prebuilt image flashed on the printer host, its embedded build hash checked against the config first | not run | 268 |
| `cargo fw flash` without `--device` (K-735): the SKR and the Eddy USB built, pre-checked and flashed in one run; one board unreachable refuses before anything is written | not run | 397 |
| `cargo fw flash` without `--device` (K-735) on the Sovol Zero: the CAN toolhead pre-checked and flashed first through the H750 bridge, then the bridge | not run | 398 |
| saved images in a release package (K-737): every image a packaged `ks-fw` builds kept in `$KISEKI_DATA/firmware-builds/<YYYYMMDD>-<release id>/` (K-853: the one data directory, also holding the package's cargo target `fw-target/`) by board, device and build hash with a key of everything in the build; `ks-fw flash`/`debug-run` use a saved one whose key matches exactly, through the `--elf` identity check, no cargo (`--force-rebuild` builds). Key format 2 (K-785): the firmware source id (`ks-fw source-id`, SHA-256 of `fw/`, the crates it uses and `Cargo.toml`) and the board's `based-on` files instead of the RELEASE text, the compiler an `info` line only; the vendored source replacement moved to the package root's `.cargo/config.toml`. Built on another machine (K-786): `ks-fw build-request` (request zip, no cargo), `ks-fw build <request.zip>` (images zip), `ks-fw import`, `flash` without `--device` looking up before cargo and refusing a miss without cargo. Through the daemon (K-788): `GET /api/firmware/request` and `PUT /api/firmware/images` run the package's own `ks-fw` as a child (128 MiB counted as received, one upload at a time, staging removed after and at start; `404 unavailable` outside a package). From the desktop (K-789): `ks-fw build --printer URL [--token TOKEN\|PASSWORD] [--out FILE]` fetches the request, builds it as `build <request.zip>` does and uploads the images once, printing the daemon's per-image result. Over the LAN without a daemon (K-884): `ks-fw build --use-remote-builder` makes the request and listens on port 8781 with the daemon's paths (plus `POST /api/firmware/failed` and a build-session header), importing in-process; `ks-fw remote-builder --printer HOST` polls every 5 s, builds and uploads or reports the failure, until stopped | not run on a printer (tests with fake packages, a cargo stand-in and fake ELFs; one real request build of an SKR image on the build machine; hwtest 400, K-790; through the daemon hwtest 401, K-791; over the LAN with a remote builder hwtest 416, K-886) (tests with a fake package and fake ELFs; on the build machine an x86_64 package had the checkout's source id vendored and not, and its vendored source built offline) | 393 |
| image's build options checked at connect | not run | 223 |
| build hash split (K-622): decoded must-match word (CPU, flash size or boot2, bootloader offset, board, link kind) over a 32-bit config hash; startup refuses any difference, decoded (`--allow-firmware-mismatch` warns); the flash step compares the image with the running one (config hash: a note; link kind: `--allow-link-change`; the rest, and a running image from before the split: `--force-firmware-change`, so every board needs it once); every image's hash changed | not run | 366 |
| image id (K-475): a 32-bit hash of the image's loadable bytes written into every image by `ks-fw build` (`IMAGE_ID` static), reported in identify after the frozen core (wire change, `SCHEMA_HASH` changed), shown by `ks-device identify`/`devices` and the daemon's status (`machine.devices[].image_id`, `devices.<name>.image_id`), compared by the flash's come-back check on USB and CAN | not run | 404 |
| overrun guard, boot checks, lock-outs, logger flood on purpose-built test images | not run | 149, 154, 156, 157, 168 |

## Firmware images

Flash used is text plus data, measured with `arm-none-eabi-size`. The
current figures and budgets are in "Size" in
[`fw/README.md`](../../fw/README.md). Every link fails above its size
budget, 85 % by default.

| image | command | flash used | of |
|---|---|---|---|
| SKR Mini E3 V3.0, USB | `cargo fw build --board btt-skr-mini-e3-v3.0` | 129 500 B (ksk-npum, 2026-12-05) | 504 KiB (25 %) |
| SKR Mini E3 V3.0, probe on EXP1 | `cargo fw build --board btt-skr-mini-e3-v3.0 --config-node 'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"' --config-node 'eddy-probe "p" bus="b" {}'` | 160 444 B (ksk-i5di) | 504 KiB |
| SKR Mini E3 V3.0, bench image | `cargo fw build --board btt-skr-mini-e3-v3.0 --features bench-stream` | 152 872 B | 504 KiB |
| EBB36, CAN | `cargo fw build --board btt-ebb36-v1.2` | 88 668 B, logging off (ksk-npum) | 120 KiB (72 %) |
| EBB36, USB | `cargo fw build --board btt-ebb36-v1.2 --config-node 'link "usb"'` | 85 880 B, logging off | 120 KiB (70 %) |
| EBB36, CAN, logging on (debug image) | `cargo fw build --board btt-ebb36-v1.2 --config-node 'firmware { log #true }'` | 104 848 B | 120 KiB (85 %, not held to the budget: PROPOSED) |
| EBB36, CAN, eddy probe | `cargo fw build --board btt-ebb36-v1.2 --config-node 'i2c-bus "b" scl="main:I2C.3" sda="main:I2C.4"' --config-node 'eddy-probe "p" bus="b" {}'` | 104 192 B, logging off (ksk-npum) | 120 KiB (85 %; listed exception, ksk-k1u0) |
| Octopus V1.1 H723, USB | `cargo fw build --board btt-octopus-v1.1-h723` | 139 812 B, logging on (ksk-exc3, 2026-12-06) | 384 KiB, the chip's flash after Katapult's offset (35.6 %) |
| Sovol Zero main board (STM32H750), USB | `cargo fw build --board sovol-zero-main` | 134 868 B, logging on (ksk-on50, 2026-12-09; ends past 0x0804_0000, the flash hwtest 327 is about, first written by hwtest 324) | 896 KiB, the 1 MiB assumed (user decision 2026-12-08) after Katapult's offset (14.7 %) |
| Sovol Zero toolhead (STM32F103xB), CAN (build check: no LED known) | `cargo fw build --board sovol-zero-toolhead` | with the extruder driven (K-639, 2026-12-11, opt-level s, logging off): 81 512 B; with the LIS2DW12 94 352 B; with the LDC1612 on I2C2 and the LIS2DW12 109 936 B. Before (extruder unused): 73 412 B, with both sensors 102 432 B | 120 KiB, 128 KiB after Katapult's 8 KiB (66.3 %; 89.5 % with both sensors, 3 113 B left of the 92 % budget, user decision 2026-12-11; logging on with both sensors only with the extruder unused) |
| STM32F103 USB link (ksk-pirk; fixture board `fw/test-configs/boards/stm32f103-usb-check.board.kdl`, no real board) | `cargo fw build --test-config fw/test-configs/f1-usb.kdl` | 94 876 B, logging on; 79 260 B logging off (2026-12-09) | 504 KiB (18.4 %) |

## Implemented

Tested on the simulator. The two tables above say which of these have also
run on hardware.

| subject | chapter | reference |
|---|---|---|
| protocol over in-memory links, ptys and virtual CAN; CAN discovery | 3 | `docs/protocol.md` |
| bit-exact streaming, credit, faults | 3, 4 | `docs/motion.md` |
| print-time queue with lookahead, extruder as a motion axis | 4, 9 | `docs/host-architecture.md` |
| cartesian and CoreXY kinematics (`KinematicsModel` trait, `Kinematics` enum; positions, membership, per-motor limits and the exact-segment path through the trait, a kinematics without `linear()` refused at config load (bring-up keeps the check as a backstop), every queued move and single toolhead move checked against the kinematics; homing (`PerAxis` through `const_share`, no position needed before the reference, `Motors` refused) and config validation through the trait, a homing axis without constant shares refused at load; the rows written once, `Role::row` gone; every failure path of the seam run end to end on the simulator with a test-only non-linear kinematics, K-593: a triggered stop without a toolhead position faults the machine, the sensorless TCOOLTHRS takes the exact homing share; refused until built: kinematics needing fitted segments, motor-space homing; reach checks during homing on unhomed coordinates are a known defect, K-613) | 4 | `kiseki-config/src/kinematics.rs` |
| TMC2209 socket lines (H7: Octopus, Manta; the H750 since ksk-on50; the F103's one line on PA12 since K-639, one timer re-synchronised on TIM1_ETR) timed by DMA, no masked software UART: register reads during motion, homing and probing; the decoder host-tested against a simulated line and chip, the device rule in fw-core and the simulator; a soldered TMC2209 on its own line (board `comm-pin ... address=`, the Sovol Zero's Z) in the image's driver table with the board's facts and gated from boot, end to end on the Sovol Zero simulation (hardware tests 283 to 285, 339 to 341) | 6 | `docs/tmc2209.md` "Socket lines" |
| TMC5160 drivers on SPI (soldered with their own chip select, or modules in sockets whose line is the chip select) on a hardware or bit-banged (`gpio`) SPI bus: the two-datagram job with the write mirror check in fw-core, the bit-banged master host-tested against a pin-level chip model, the host's GLOBALSCALER/IRUN rule and verified setup, a simulated TMC5160 and end-to-end bring-up and failure tests (Octopus modules, the Sovol Zero simulation's soldered X/Y); no sensorless homing or retune on the TMC5160 yet (hardware tests 329 to 332) | 6 | `docs/tmc5160.md` |
| triggered stops, local and relayed; homing; sensorless homing; the `STALLGUARD_TUNE` helper on a shared UART and on socket lines (Trident, CoreXY X and Y; hardware tests 281, 286) | 8 | `docs/triggered-stops.md` |
| driver current and chopper changed on an enabled motor at standstill, no release (ksk-k5sd): the device accepts the retune registers on an enabled idle motor, the host writes only what differs without raising a coil current above the higher of the two; sensorless homing and `STALLGUARD_TUNE` release no motor, so Z may home sensorlessly with a SpreadCycle DIAG stepper and `current=` (ksk-cibe; hardware tests 297, 298) | 6, 8 | `docs/tmc2209.md` "Changing the drive of an enabled motor" |
| eddy probe: mesh by static readings (calibration and Z homing have run on hardware, 96 and 216, see above) | 8 | `docs/eddy-probe.md` |
| saved data and `depends-on` (K-864, first slice of K-422): `<stem>.saved-data.kdl` beside the top-level config loaded as the last layer; `depends-on <path> [{ values }]` guards a block in any layered file (printer configs and board files); one save path (`kiseki_config::saved_data::save`, text edited at the block's span, atomic write); the eddy probe calibration saved there (its own file, loader and `calibration` option removed). Only the eddy calibration saves so far; heater fit, shaper and the rest are later slices. Not run on hardware: the eddy calibration on the bench saves through it (hwtest 407, K-867) | 9 | `docs/config.md` "Saved data" |
| eddy travel guard, slice 1: the X/Y travel of `probe-at`, Z tilt and the bed mesh with the eddy probe is a triggered move that stops before a bed within the guard height under the coil (relayed or local; X/Y unhomed after a stop above 50 mm/s; hardware tests 292 to 295). Its known limit (no protection for a bed sloped toward the nozzle's side of the coil, e.g. the Ender's +X side) is closed by slice 2 below | 8 | `docs/host-architecture.md` |
| eddy travel guard, slice 2: `probing { guard-height <mm> \| "off"; guard-slope <percent> }` (defaults the distance `min(1, (scan-height - D)/2)` and 2.5 %, the larger per move; the slope's need the same in every direction, from the coil offset and each move's speed; a slope the scan-height cannot cover refused at load naming the scan-height); the Z descent to `scan-height` and eddy Z homing's move to `xy-position` (also Z tilt's travel back to the homing point) guarded too; a guard stop in `G28` unhomes every axis; at most one blind lift of an unhomed Z until Z homes; the Ender covered up to 2.5 % in every direction, the Trident eddy fixture up to 3.86 % (hardware tests 292, 294, 299) | 8 | `docs/host-architecture.md` |
| eddy travel guard, slice 3: with an eddy Z endstop and the guard on, Z tilt's travel clearance (`scan-height >= max(max-skew, max-total-correction) + 1`) is not required where `guard-slope` covers the racking's slope over the pivots (racking / narrowest pivot width: the Trident eddy fixture 0.56 %, the real Trident's limits 1.13 %); else the rule stays and its message names `guard-slope`, the racking and `scan-height`; switch probe unchanged. Review fix: Z tilt's correction move (the toolhead parked at `scan-height` while the Z motors move together in one move, not watched by the guard) has its own load-time and run-time rule on the eddy path, `scan-height >= H + 1` with `H` the highest the bed can stand under the parked nozzle (each correction leaves the bed level at its height over the pivots' centre), and that level widens the Z tilt reading window (fixture: at least 1.70, its lowest 1.94 unchanged; real Trident limits 2.40). Also the slice 2 delta-review minors: "raise Z first" advice where a stop did not lift Z, the blind lift before the homing move counted before it runs, its refusal "Z did not move" (hardware test 300) | 8 | `docs/host-architecture.md` |
| Z tilt (switch probe, eddy probe), bed mesh; mesh over part of the region (`MESH_MIN`/`MESH_MAX`, `ADAPTIVE=1` from the job file's extents read ahead; hardware tests 278, 279) | 8 | `docs/host-architecture.md` "Region of a run" |
| Z tilt coarse steps (both probe kinds): a bed needing more than `max-correction` at a screw within `max-total-correction` and `max-skew` levelled in steps of at most `max-correction` (at most `ceil(T/m)+1`), the nozzle parked over the pivots' centre for each step and its undo, each step checked against the declared pivots' prediction (undone with the pivot message when off by more than a quarter of the step plus twice `sample-tolerance`), Z homed again before the normal rounds; beyond the caps refused before any Z motor moves with the turn by hand per screw; eddy travels at 50 mm/s after a step so a guard stop keeps X/Y homed for the undo; `z-tilt { coarse #false }`; `D_cap` and a load note (hardware tests 313, 314) | 8 | `docs/host-architecture.md` "Coarse steps" |
| input shaping (zv, mzv, zvd), pressure advance | 4, 9 | `docs/host-architecture.md` "Input shaping and pressure advance" (hardware tests 176 to 178) |
| thermal control and device-side safety | 7 | `docs/thermal.md` |
| addressable LEDs (neopixel): timer + DMA driver on the G0, chunked frames, simulated chain | 7 | `docs/thermal.md` "Addressable LEDs" (hardware tests 182 to 184) |
| print jobs, telemetry, monitor, web UI (print jobs and the web pages have run on hardware) | 9 | `docs/monitor.md` |
| fans tied to motor enable, temperature sensors, cooling fans, single-colour LEDs | 7 | `docs/thermal.md` "Bound fans", "LEDs" |
| cubic segments for dense stretches | 4 | `docs/motion.md` "Cubic fit of dense stretches" |
| RP2040 probe-only device (Eddy USB): Z homing through the host relay (hardware: 216, stepped approach; the continuous approach is simulator only) | 5, 8 | `docs/rp2040.md` |
| firmware build tool (`cargo fw`): options from a board or a printer config, options in the build hash; `build`, `plan` and `clippy` of a printer config without `--device` cover every device (K-761; `build` saves each image with its key in `--out DIR` or a release package's `$KISEKI_DATA/firmware-builds/`); `flash` without `--device` builds every device, pre-checks every one, then flashes each, CAN first (K-735; never run on hardware) | 11 | `docs/dev/11-build-system.md` |
| firmware test configs (ksk-kxs9): every checked image a file in `fw/test-configs/` (`cargo fw build --test-config <file>`, `cargo fw plan` `test:` and `same as:`; `scripts/check-fw.sh [full] [--out DIR] [NAME...]`), `debug-run` under a debug probe (hardware test 352), `options-file` and the rust-analyzer view; the development path removed (user decision 2026-12-08): no `KISEKI_*` option variables (refused until K-775, now ignored: only `KISEKI_FW_*` is the tool's own and refused), no default board or default features, no `fw/` aliases or runners, a bare `cargo build` in `fw/` fails at once | 11 | `docs/dev/11-build-system.md` |
| analyser mirror pins from the printer config (`stepper-mirror`, K-631): a motion-tick marker and per-stepper STEP and DIR mirrors in any STM32 image, each on its own pin's port and switched in that pin's BSRR write (STEP pins on several ports, the Sovol Zero main board); the `step-mirror` option and its build hash term expected by the host; pins the board uses refused at `check`; built (test config `skr-mirror`, a G0 burst image under the tick-code guard; full set `zero-main-mirror`, `skr-precise-interrupt-mirror`), not run on hardware (hardware test 370) | 11 | `docs/config.md` "Analyser mirror pins", `fw/README.md` |
| one host process per device (lock files), host liveness (reads never restart the host-loss timer) | 3, 9 | `docs/protocol.md` "Host liveness" (hardware tests 227, 228) |
| firmware flash step (`cargo fw flash`): probe-rs, Katapult over USB and over CAN, RP2040 ROM bootloader (PICOBOOT and `--uf2-dir`); the RP2040 path (233, 234) and the Katapult-over-USB client (45) have run on hardware, the rest on the simulator and fakes only (hardware tests 229 to 232, 235 to 238); a board on another schema (K-924: the frozen bootloader request and `kiseki/chip-id`, wire change, `SCHEMA_HASH` changed; on CAN an image without the chip-id message is told as the one new Katapult node) on the simulator only (hardware test 418); a CAN board running Klipper, named by `--katapult-uuid` and answering the Katapult query as another firmware, rebooted into Katapult by Klipper's admin request `[0x02, uuid]` (K-925) on the simulator only (hardware test 419); a USB board (its own `cdc_acm` port) answering neither Identify nor as Katapult, running Klipper on a `--port` or a hung Kiseki image found by its id, reset into Katapult by the 1200-baud touch (K-929) on fakes only (hardware test 420) | 11 | `docs/user/05-flashing.md`, `docs/dev/11-build-system.md` "Flashing" |
| board mode as an in-memory config (`--config-node`), board-level `eddy-probe` named by `from=`, I2C bus speed and pull-ups set at run time (hardware tests 245, 246) | 11 | `docs/dev/11-build-system.md` |
| daemon: the API on a Unix socket and a WebSocket (every address by default since K-938, behind the password), the shared console, one print job, the emergency stop latch, the web control page | 9 | `docs/dev/09-host.md` |
| daemon on real devices: retry in `no-device`, `session.reconnect` after a lost link (hardware tests 196 to 201) | 9 | `docs/dev/09-host.md` |
| daemon: `config.reload` and SIGHUP, `machine.abort`, `queue.clear`, `log.get` (hardware tests 220, 221) | 9 | `docs/dev/09-host.md` |
| daemon: uploads, `files.delete`, the job journal with the `interrupted` last job after a restart (hardware test 225) | 9 | `docs/dev/09-host.md` |
| daemon: console lines during a print and while paused, under an allow-list (hardware test 226) | 9 | `docs/dev/09-host.md` |
| the programs: `ks-printer` with its one-shot `check`, `run` and `exec`; `ks` as the daemon's client; the device tool `ks-device` (hardware tests 251 to 254) | 9 | `docs/dev/09-host.md` |
| eddy calibration through the daemon (`eddy.*`, `ks eddy`, web `#/calibration`), force-move replacing the jog, probe homing from any height (hardware tests 239 to 244) | 8, 9 | `docs/eddy-probe.md` |
| builtin heater commands `SET_HEATER_TEMPERATURE`, `TEMPERATURE_WAIT` (passive range wait on a sensor or a heater's thermistor), `TURN_OFF_HEATERS` (every heater off, queued targets cut off) from the console and in jobs (hardware tests 259 to 261) | 7, 9 | `docs/thermal.md` |
| `SET_VELOCITY_LIMIT`: toolhead limits for later moves, capped at the config, reset per job | 9 | `docs/host-architecture.md` |
| resonance slice 1a: input shapers changed by a job restored at its end on every path; macro names for the toolhead and kinematics limits, the last move's cruise speed and the shapers (simulator only; host logic, no hardware test) | 9 | `docs/host-architecture.md` "Input shaping and pressure advance" |
| resonance slice 1b: `RINGING_TOWER`, `RINGING_RESULT` and `SHAPER_TOWER` config macros in the Ender 3 and Trident configs (simulator only, never printed; hwtests 287, 288) | 9 | `docs/user/09-macros.md` "Ringing tower" |
| resonance slice 3 (ksk-qrcv, ksk-maqx, ksk-po2c): wire `kiseki/accel/cfg`, `/stream`, topic `/batch` (`SCHEMA_HASH` changed: every board, the bench Ender 3's SKR and Eddy USB included, needs a reflash before it talks to a daemon built from this commit), fw-core `accel` module (stream state board-owned: no RAM and +88 B of wire table in images without the sensor), `kiseki-host` client and `AccelStream` assembler, config `accelerometer`/`resonance-test`, the simulated ADXL345 and device task, the simulated printer's mechanical plant (single mode, two masses, CoreXY cross term) and end-to-end stream tests; the stream's bounds on a CAN bus (a time limit of at most 120 s, at most 50 % of the bus enforced by the device, no stream while a trigger is armed; delta review (ksk-dq4h): a stream holds at most one queued datagram, so thermal reports, Credits and fault records keep their time on a CAN link slower than the stream, at most 30 stream frames ahead of a fault message, a host-chosen stream id in every batch (`SCHEMA_HASH` changed again: reflash), 1600 Hz at 1 Mbit/s the CAN rate known to fit, 3200 Hz on CAN accepted with a warning (the loss expected there is from the simulator's CAN model, deliberately pessimistic at two frame times per frame, not a measurement; slice 5's hardware test gives the real figures); while a stream fills its CAN path every queued move on the machine is refused with a machine fault, so no measurement can run at those rates: accepted, the remedy is the lower rate (user, 2026-12-06, ksk-52un; refusal and transmit timestamps filed as ksk-aohv, ksk-3lkv)); ADXL345 facts checked against datasheet Rev. 0 only; the firmware reads it since slice 5 (next row) | 9 | `docs/protocol.md` |
| resonance slice 4 (ksk-wrp4): excitation generator as the queue's exclusive source (no lookahead or shaping), measurement run, `resonance.check`/`measure`/`last`/`apply` (simulator only; the pre-flight covers a stop at any moment; the firmware that reads the sensor is slice 5, never run on hardware; hwtests 308 to 311) | 4, 9 | `docs/config.md` "Accelerometer and resonance test" |
| resonance slice 5 (ksk-wwyf): STM32G0B1 SPI (EBB36 SPI2, DMA1 CH4/CH5) and the ADXL345 task (host-tested on a mock bus), built into a device's image only when the config has an `accelerometer` on it, on a declared SPI bus (`spi-bus "accel" from="tool:SPI2"`, named by `accelerometer ... bus="accel"`; build options `spi-bus "SPI2"` and `accelerometer "ADXL345"`, ksk-kery; H723 and RP2040 refused); a chip that reset is reconfigured at the next stream start and reported (`NotConfigured`) within 8 polls during one; EBB36 images without it unchanged; with it about +10.9 KiB: the accelerometer-only CAN image has about 17 KiB left of the 95 % budget, only the image with both the eddy probe and the accelerometer is tight (2 136 bytes left (114 600 of 116 736) when slice 5 landed); **the committed Trident config does not declare the sensor** (ksk-vbyg): `cargo fw build --config configs/printers/trident-manta-ebb36.kdl --device tool` builds an image that cannot serve it, so a measurement on the Trident needs `spi-bus "accel" from="tool:SPI2"` and `accelerometer "toolhead" from="tool:ADXL345" bus="accel"` added to the config first, then a rebuild and reflash of the toolhead; datasheet Rev. 0 only; **never run on hardware** (hwtests listed in the handoff) | 5 | `fw/README.md` "Accelerometer" |
| LIS2DW12 accelerometer (ksk-bthe): a second chip beside the ADXL345 through one shared sampling task (`accel_task` over an `AccelChip` description; the ADXL345's behaviour and tests unchanged); the board resource's `kind="lis2dw12"` picks it (firmware, config, host scaling, simulator); wire `AccelKind::Lis2dw12` (`SCHEMA_HASH` changed: reflash); 800 and 1600 Hz only (3200 refused by config and device); 3 start samples dropped; datasheet DS11811 Rev 9; built only for the G0 fixture board `fw/test-configs/boards/stm32g0b1-lis2dw-check.board.kdl` (100 264 B text, never flashed); the ADXL345 images +0.6 KiB (eddy + accelerometer EBB36 image: 1 532 bytes left of its 95 % budget); simulator measurement with the Zero's x, z, y mounting; the Sovol Zero toolhead's wiring (F1 SPI2) is ksk-iwoq; **never run on hardware** (hwtests 349 to 351) | 5 | `fw/README.md` "Accelerometer" |
| LIS2DW12 on the Sovol Zero toolhead (ksk-iwoq): the STM32F103 image reads it on SPI2 (PB13/PB14/PB15, CS PB12) with DMA1 channels 4 (RX) and 5 (TX), mode 3 at 2.25 MHz (APB1 36 MHz / 16, the fastest divider at or below the chip's 4 MHz; G0 unchanged at 4 MHz); config and `cargo fw` accept an accelerometer on an F103 device (H7, RP2040 still refused; F1 on SPI2 only); image 125 508 + 188 B (24 % of the window); **never run on hardware** (hwtests 349 to 351, gated by 333) | 5 | `fw/README.md` "Accelerometer" |
| Eddy probe on the Sovol Zero toolhead (K-553): the STM32F103 image drives I2C2 (PB10/PB11; embassy-stm32's I2C v1, DMA1 CH4 TX / CH5 RX, I2C2_EV/ER) for the LDC1612 when the config declares the bus (no internal pull-ups on the F1: refused by the config); with the LIS2DW12 in the same image the two share DMA1 channels 4/5, one sensor at a time (user decision 2026-12-09): the eddy probe holds them and samples only while its config job runs, its stream is on or an eddy trigger is armed, the accelerometer while its job or stream runs; the other's activation is refused naming it (wire: `EddyProbeError::AccelActive`, `AccelError::EddyProbeActive`, `SCHEMA_HASH` changed); the host holds the eddy stream on through every eddy operation on such a device; image 102 432 B with both; every driver build on the F1 preceded by the I2C erratum's busy-flag sequence and a 9-clock bus recovery (K-614); the Zero config's eddy probe node is in `sovol-zero.kdl` (K-608); **never run on hardware** (hwtests 360 to 362) | 5 | `docs/eddy-probe.md` "Sovol Zero toolhead" and "DMA shared with the accelerometer" |
| accelerometer recording at rest (K-635): `ks accel record NAME [--rate] [--range] [--seconds] [FILE]` through `accel.record` and `accel.data`: a named accelerometer at a rate and range for up to 120 s, nothing moved (motors released or enabled); per-axis mean, noise and low bits, gaps, overflows and batch statuses, the timing fit over the whole stream and per stretch between overflows, every device clock model's uncertainty, the alignment bound `resonance.measure` uses with its terms (K-642); FILE gets every sample and read as CSV (simulator only; serves hwtests 349, 350 and the EBB36 ADXL345 ones) | 9 | `docs/user/06-running-kiseki.md` "Recording an accelerometer at rest" |
| resonance slice 6 (ksk-qgcu): the "Resonance" section of the web `#/calibration` page over `resonance.check`/`measure`/`last`/`apply`: check, measure X/Y after a passing check, the running measurement from any client with its progress and stops, the result with a uPlot plot and the candidate table, config text with copy, apply now; tested against exchanges recorded from `--sim` daemons (simulator only; the fitted model curve is not drawn: not in the API, ksk-s1bm) | 9 | `docs/user/06-running-kiseki.md` "On the web page" |
| `G2`/`G3` arcs in the XY plane (I/J and R, full circles, helix), cut into chords within 0.01 mm and queued as `G1` moves (simulator only; host geometry, no hardware test) | 9 | `docs/user/08-supported-gcode.md` "Arcs" |
| firmware retraction: `G10`/`G11` from the extruder's `retraction` settings, optional z-hop, as extrude-only and Z-only moves through the queue (hardware test 276) | 9 | `docs/config.md` "Firmware retraction" |
| live G-code offset: `SET_GCODE_OFFSET`, `gcode_offset.set`/`adjust`, `ks offset`, web Z buttons (hardware test 255) | 9 | `docs/config.md` |
| exclude object, slice 1 (G-code layer): `EXCLUDE_OBJECT_DEFINE`/`_START`/`_END` built-ins, `EXCLUDE_OBJECT` from the console, files and macros, skipped moves with the file's position, E and retraction tracked, rejoin with the retraction balance (`exclude-object { retraction-correction #false }` turns the replay off, ksk-iro8); checked against OrcaSlicer output (simulator only) | 9 | `docs/user/08-supported-gcode.md` |
| exclude object, slice 2: `job.objects`, `job.exclude_object`, `current_object`/`excluded_objects`/`object_count` in the job and `last_job`, event lines, `ks objects`/`exclude NAME`, job identifier `id`/`job` binding an exclusion to its job (ksk-6b6k) (simulator only; hwtest 282) | 9 | `docs/user/08-supported-gcode.md` |
| exclude object, slice 3: Objects panel on `#/control` (plate in bed coordinates, outlines or centre dots, current and excluded states, list fallback, select and confirm, one `job.exclude_object` with the job identifier); component tests only, not viewed in a browser (simulator only; hwtest 282) | 9 | `docs/user/08-supported-gcode.md` |
| resonance analysis library (`kiseki-machine::resonance`, slice 2): H1 response, orientation and scale checks, joint modal fit on the complex H1, shaper scoring with `shaping::residual` (predicted ringing after a corner and its worst case within ±5 %, decision 10), suggestion with an unresolved flag, config text; tested on synthetic plants only, driven by the slice 4 measurement on the simulator | 4 |  |
| `ks console` with its own line editor (history, completion, output above the prompt) | 9 | `docs/user/06-running-kiseki.md` |
| TUI redesign, stage 0 (K-909): `kiseki-cli` is a library too (`kiseki_cli`), ratatui 0.30; `ks-tui` (crate `kiseki-tui`) with the shell (top bar with the STOP chip, seven tabs of which the Console is built, banners, footer), today's TUI as the Console tab, the emergency stop on Ctrl-\ pressed twice from its own thread over its own Unix connection, a session that stays up and reconnects (nothing typed while down is sent); `ks tui` starts it; deploy and the release package ship it (simulator and in-process tests in virtual time; run once by hand in a pty against `ks-printer serve --sim`; stages 1 to 6 not built) | 9 | `docs/user/06-running-kiseki.md` "The TUI", `docs/proposals/tui-proposal.md` "As built: stage 0" |
| TUI redesign, stage 1 (K-910): the Dashboard (default tab) with Job, Toolhead, Live tune, Temperatures (a chart of what the TUI has seen), Console and Machine panels in three or two columns; focus, zoom, footer-driven keys with the web page's enable rules and reasons, question lines (only `y`, after 500 ms; withdrawn after 10 s, by any other key, a sent stop or session loss), number fields with the web page's parser, the `:` line with a completion popup, `?`; requests through the console session (`Input::Send`) (in-process daemon tests in virtual time and snapshots; run once by hand in tmux against `ks-printer serve --sim --sim-realtime`; stages 2 to 6 not built) | 9 | `docs/user/06-running-kiseki.md` "The Dashboard", `docs/proposals/tui-proposal.md` "As built: stage 1" |
| TUI redesign, stage 2 (K-911): the Tune (Live tune, Fans and outputs, Temperatures, Objects), Files (Files, Macros, Job) and Machine (Machine in full, Fans and outputs) tabs; files sorted and searched, print, delete (asks), upload of a local file over the TCP port with progress (`--http`, `--token`); macros by group with a parameter form, hidden ones zoomed; the job's objects as a plate in cells and a list, exclude (asks); fans with bars, free fans adjustable, LEDs read-only; the Machine panel's details and reload, abort, clear queue (ask), skip dwell, motors on, release (asks) (in-process daemon tests in virtual time, snapshots; run once by hand in tmux against `ks-printer serve --sim --sim-realtime`; stages 3 to 6 not built) | 9 | `docs/user/06-running-kiseki.md` "The Tune, Files and Machine tabs", `docs/proposals/tui-proposal.md` "As built: stage 2" |
| API object model, slice OM1: objects per configured thing and singletons (`toolheads.t0` and the `toolhead` view, `motion` with the limits in force, `shaper`, `gcode_offset`, ...), `objects.list`/`schema`/`get`/`subscribe`/`unsubscribe`, topic `objects` with per-connection field deltas (diagnostics never alone, merged in a slow connection's outbox), `seq` on every answer, `generation`; the schema from the Rust types (`schemars`); the state document a view of the model; config names without `"` or control characters (simulator only; hardware test 307 measures the publisher pass) | 9 | `docs/proposals/api-object-model-proposal.md` section 9 "As built: OM1" |
| API object model, slice OM1b: every field of every object is a macro name (`printer.<id>.<field path>`, `printer.toolheads.t0.*` beside `printer.toolhead.*`), resolved at config load through the schema (unknown names list what exists); read at evaluation, machine objects from a live look by the publisher's builders, the daemon's own from its last published model (`ObjectSource`); `printer.ext.<name>.<key>` a string resolved at run time (no extensions yet: always an error); the rule test of section 7.8 against `objects.get` (simulator only; no hardware dependency) | 9 | `docs/proposals/api-object-model-proposal.md` section 9 "As built: OM1b" |
| macro homed conveniences: `printer.toolhead.homed.all` and the `xy`/`xz`/`yz` pairs (`printer.homed.<leaf>` is the short form of every homed name, the single axes too, and `printer.toolheads.t0.homed.*` works as well), derived for macros, not schema fields (simulator only; no hardware dependency) | 9 | `docs/user/09-macros.md` "Printer state" |
| macro job object bounds (K-712): `printer.job.objects.count`, `.all.<x\|y\|z>.<min\|max\|center>` and `.<index>.<x\|y\|z>.<min\|max\|center>`, X/Y from the labels (outline, centre) and Z from the extruding moves inside the object's markers, of the job's file read ahead (an unscanned job is an error; simulator only; no hardware dependency) | 9 | `docs/user/09-macros.md` "Printer state" |
| API object model, slice OM2: the control and calibration pages on a typed object store over `objects.subscribe` (merged wants, `collection.*` expanded from `objects.list`, deltas, a new generation and a reconnect subscribe again); `ks status`, `temps`, `offset`, the eddy words, the console and the TUI read objects (the `Mirror` in `kiseki-api`), output unchanged; `ks model list/get/watch`; the `state` topic retired since (the one-shot `run` and the daemon's tests read objects; `state.get` stays) and the `console` topic replays its last 200 entries (simulator only; component tests for the pages, not viewed in a browser) | 9 | `docs/proposals/api-object-model-proposal.md` section 9 "As built: OM2" |
| API tokens on the daemon's TCP port (front door slice 4, ksk-a8pp): `<data>/state/<printer>/tokens` (0600), `ks-printer token add/list/remove`, required off loopback and with `--require-token` (refuses to start without one when the password is off), the printer config's password (K-920: `machine { password }`, default `kiseki` with a startup warning, `#false` off; clients send its SHA-256 credential, taken as one more token named `(password)`, set again on every config load, a change closing its connections; a config that does not load at start gives the default (user decision); wrong credentials slowed daemon-wide to about one a second after 10, `429` unchecked while 8 wait; an update opens a token-only networked daemon to `kiseki` until a password is set; `--token`/`KISEKI_TOKEN` in `ks monitor`, `ks upload`, `ks-fw build --printer`, `ks-moonraker --daemon-token`, the web form hashing in the page), Bearer or the login cookie, K-938: `serve` listens on `0.0.0.0:8780` by default and a port with a login allows every `Origin` unless `--allow-origin` restricts it (loopback without a login keeps the check), `ks monitor`/`ks upload`/`ks-moonraker` send the default password when given no token, the web form is one field and "Connect", fixed `401` before any upgrade or body, re-read on change and SIGHUP with a removed token's connections closed; the web login form (simulator and in-process servers; component tests for the form, not viewed in a browser) | 9 | `docs/dev/09-host.md` |
| the monitor's feed in the daemon (K-668): telemetry on by default (`--no-telemetry`, `--telemetry-history-mb N`, 32 MB), the `monitor-feed` thread fed by the sampler's sink, `/monitor/ws` and `/monitor/history` served on the daemon's port behind the token, Origin and method checks (8 feed clients, 2 range requests, `503` beyond; `404` with telemetry off); a panic in the feed contained (feed off, `503`, a warn event, printing continues) while a panic in the sampler still halts; the reverse proxy, `--monitor` and `--no-monitor` removed; the Monitor page's banners and the dev proxy follow (virtual-time daemon with real sockets; not run on hardware: hwtest 382) | 9 | `docs/monitor.md` "The feed in the daemon" |
| the monitor's client tools (K-669, slice 3): `ks monitor` (TUI, `--plain`, `--record`, `--url`, `--token`) over the daemon's `/monitor/ws`; `ks-printer replay FILE` (the feed code and the web app over a recording, pacing and gap skipping as the old `--replay`); a one-shot's feed with `--telemetry --listen`; the `kiseki-monitor` binary, the raw telemetry socket and `--telemetry[=PATH\|ADDR:PORT]`, the systemd example and the deploy line removed (simulator, in-process and loopback tests; not run on hardware) | 9 | `docs/monitor.md` |
| `ks-moonraker` stages 1 and 2 (K-719, K-720, K-728): a Moonraker-compatible HTTP and JSON-RPC WebSocket API in front of the daemon (new crate `crates/kiseki-moonraker`), so Fluidd and Mainsail can drive a Kiseki printer: the path-to-method naming rule from one route table, `/websocket` and `POST /server/jsonrpc`, the printer objects built from the daemon's object model (`webhooks`, `print_stats`, `virtual_sdcard`, `toolhead`, `gcode_move`, `motion_report`, `extruder`, `heater_bed`, `heater_generic`, `heaters`, fans, `temperature_sensor`, `idle_timeout`, `display_status`, `pause_resume`, `system_stats`, a minimal `configfile`) with per-client subscriptions and `notify_status_update`, console G-code with the Klipper command intercepts (`PAUSE`, `RESUME`, `CANCEL_PRINT`, `M112`, `RESTART`, `FIRMWARE_RESTART`, `SDCARD_PRINT_FILE`, `G28` enabling the motors when they are released), print control, the flat `gcodes` root (listing and download read the daemon's directory for modification times, uploads go through its `PUT`, deletes through `files.delete`, `notify_filelist_changed` from a 2 s poll), a persistent key/value store, the G-code metadata and thumbnails parsed out of the files themselves (PrusaSlicer, SuperSlicer, Orca/Bambu, Cura; bounded reads, cached in the shim's data directory, `server.files.metadata`/`.metascan`/`.thumbnails`, `extended` listings, the images served under `gcodes/.thumbs/`, `print_stats.info.total_layer`), the shim's own print history built from the job's transitions (`server.history.*`, persisted, `notify_history_changed`, metadata in each entry, a restart mid-print resolved), the temperature store (1 Hz, 1200 samples a sensor) and the G-code store (1000 entries), trusted-range access with CORS and `--static` (acting endpoints `POST` only, cross-site browser requests refused, the shim's own page allowed), reconnection with `notify_klippy_disconnected`/`_ready`, and valid empty answers for updates, announcements, power and the job queue; the state the daemon does not publish is a placeholder (K-717). Simulator only: driven as a front end does against a virtual-time daemon with real sockets; **never run against a real Fluidd or Mainsail**, and not on hardware | 9 | `docs/user/13-moonraker-shim.md` |
| `ks-moonraker` stage 3 (K-721): `configfile.config`/`settings` synthesised from the object model, the macros and the mesh (every section the objects above imply, with the heaters' `max_temp`, the axis limits, the nozzle and filament diameter, the fan heater links, `neopixel` chain counts, the shaper in force and the macros' descriptions); `bed_mesh` as the one profile `default` and `BED_MESH_PROFILE` answered honestly; `exclude_object` from the `job` object and the `job.objects` method, with `EXCLUDE_OBJECT NAME=` translated to `job.exclude_object`; `gcode_macro <NAME>` objects, the `gcode` object's `commands` and `printer.gcode.help` from `macros.list` plus the commands the shim translates; `led`/`neopixel`, `mcu`/`mcu <n>` and `probe` objects; `server.webcams.*` CRUD in the shim's own bounded, validated file with `notify_webcams_changed` (no video is served); `machine.system_info` and `machine.proc_stats` read from `/proc` and `/sys` with a one-second sampler and `notify_proc_stat_update` while clients are connected; and a read-only `config` file root (the printer's config and the files it includes, inside its directory, listing and download only). No new dependency. Simulator only, as above: an end-to-end test reads the config, excludes an object of a running print and keeps a camera; **never run against a real Fluidd or Mainsail**, and not on hardware | 9 | `docs/user/13-moonraker-shim.md` |
| control page gaps (front door slice 6, ksk-rzgh): `machine.jog` (machine coordinates, homed axes inside the limits, the console's modal state untouched), `heater.set_target`, `heater.off_all` (a convenience, not a safety stop: queued in order, taken only while the printer is idle, refused otherwise and disabled on the page; one that finds the printer not idle when it runs faults the machine), `fan.set` (output actions since K-683, below), `GET /api/files/NAME`, `fans.<name>.rule`; the control page's jog pad, per-axis home, heater targets, fan sliders, macro buttons and download links with enable rules per daemon summary (simulator only; component tests for the page, not viewed in a browser; hwtest 315) | 9 | `docs/dev/09-host.md` |
| explicit actions slice 1 (K-683): `fan.set` and `heater.set_target` on a `daemon-actions` thread in every state (idle, during a console command or macro, printing, paused), never behind the queue or a job's lines; a conditional set under one machine-lock hold (calibration guard, stop check on `estop_seq` and a stop epoch, extrusion-minimum crossing while a job prints or a command runs); a `console` entry per action and an `info` event per change, also for `gcode_offset.*`; outputs wait while a homing or probing operation holds the machine lock (simulator only; hwtest 406, K-814) | 9 | `docs/proposals/explicit-actions-proposal.md` "As built: slice 1" |
| explicit actions slice 2 (K-685): the speed and flow factors as one shared cell of the daemon session (`MotionFactors`), written by `M220`/`M221` lines of any stream and by `factors.set` (an action, at intake in every state), read per planned move and per arc chord; 100 % at every job's start and end; a `factors` object in the model (also `printer.factors.*` for macros, `gcode_move.speed_factor`/`extrude_factor` in `ks-moonraker`); a console entry and an event per `factors.set` (simulator only; host-side, no hwtest) | 9 | `docs/proposals/explicit-actions-proposal.md` "As built: slice 2" |
| explicit actions slice 3 (K-684): `ks console` words `heater set`, `heater off`, `fan set`, `speed`, `flow`, sent at once as actions (values checked in the client) | 9 | `docs/proposals/explicit-actions-proposal.md` section 9 |
| explicit actions slice 4 (K-686): speed and flow sliders on `#/control`, sent on release only (component tests; not viewed in a browser) | 9 | `docs/proposals/explicit-actions-proposal.md` "As built: slice 4" |
| plugins slice P1a (K-750): `plugin.kdl` manifests read at config load (`plugin "name" path=...` in the printer config, options checked against the manifest; `needs` from a closed list; `command` with the macro `param` grammar, `method`, `object`, `option`, `stage` parsed and checked; `api` range 0), plugin commands in the dispatch (a macro or a second plugin with the name is a load error), macro calls to them and `printer.ext.<plugin>.<field>` checked at load, every call fails "plugin NAME is not running" (no extension host yet), `ks-printer check` lists each plugin and what it needs, `macros.list` carries the commands with `plugin` (simulator only; no hardware dependency) | 9 | `docs/proposals/plugin-interface-proposal.md` "As built: P1a", `docs/config.md` "Plugins" |
| printer diagnostics in the state document (clock figures, driver release, heater control and ADC resolution, forced fans, motor-frame position, mesh correction, microsteps, link counters, simulated toolhead and CAN bus; never a push by themselves) and the heater hold summary in batch statistics and job ends; `ks status/temps --verbose` (hardware tests 038, 065, 145, 146, 180) | 9 | `docs/dev/09-host.md` |

## Design only

| subject | document |
|---|---|
| host daemon slice 5 (extensions), object model slice OM3 (extensions publish) | `docs/host-architecture.md`, `docs/proposals/extensions-proposal.md` |
| Python extensions | `docs/proposals/extensions-proposal.md` |
| CAN stop broadcast | `docs/triggered-stops.md` |
| housekeeping in its own interrupt (contexts step 4), dual-core | `docs/proposals/firmware-contexts-proposal.md` |
| config overlays, conditionals | `docs/config.md` |
| extensions slices 2 to 5 (Python, sessions) | `docs/proposals/extensions-proposal.md` |
| plugins: `plugin.kdl` manifest, extension hosts in any language, streams, excitation, artifacts, `motor-offset` stage libraries (accepted 2026-12-14; slice P1a, the manifest at load, built: above) | `docs/proposals/plugin-interface-proposal.md` |
| `step-output "precise-ring"` on the STM32H7 (Sovol Zero main first; per-port STEP event words, 10 kHz tick; accepted 2026-12-14, K-764): slices 1 and 2 built (shared code with per-port words, `h7_ring` cost model, `tables::precise_ring_bits`, the simulator on STM32H7 devices, end to end on the Sovol Zero config; the H7 firmware, K-774: images for the Zero main board, its bench and sweep images and the Octopus H723 build in the checks); hwtest 394 run in part on the Zero (cost and lead refit applied, K-803: limit 14, lead kept at 5 ticks until the re-run; stall + ClearFault not run), 395 and 396 not run | `docs/proposals/h7-precise-ring-proposal.md` |
| motor groups: the steppers of one kinematics role share one step schedule and one merger track on precise-ring; in images with groups the limit counts schedules and follows the current grouping, images without keep today's merger and compile the group code out (they answer `get` with no group and refuse `set`; slice 4 compares them byte for byte against slice 2's); other outputs run groups ungrouped (design decided 2026-12-14, revised after review; K-809; slice 1, the merger type, landed with K-810; slice 2, reviewed and landed with K-822: the `kiseki/motor-group/set` and `get` endpoints, join and split in fw-core, and the simulated precise-ring device runs groups with that merger (`SimConfig::motor_groups`); slice 3, reviewed and landed with K-840 and K-841: 3a (K-840): the config infers a group from every role of two or more steppers, `group=#false` opts out, and the group errors (two devices, unequal microsteps per mm, motor above 7; one DIR pin for two steppers is refused by the pin check) apply whatever the step output; 3b (K-841, simulator only): the host splits at bring-up, joins at `enable` and `recover`, streams a joined group through its leader with the followers' positions derived and checked at every start, re-reads the device's grouping at `recover` and `enable`, and splits the Z group around each Z tilt correction; every row of the Z tilt failure table, a fault in the middle of a correction, host loss, a device reset and a daemon restart (also with `invert-direction` changed) are tested on the simulator with the Trident and the four-Z config, H7 and G0 ring models; slice 4, built as 4a (K-857: the `motor-groups` build option, derived only for precise-ring devices, `ks-printer check` notes, `configs/printers/trident-manta-ebb36-precise-ring.kdl`) and 4b (K-858: G0 and H7 precise-ring images with the option run `GroupMerger` with a build-time limit table, every grouping asserted, the group merger's extra DIR events and the G0's track reset in the group limits as estimates (bigfoot's Manta 3 split, 13 joined), the `Late` check on the limit in force; plain images identical up to defmt ids of same-text log calls, `scripts/compare-images.sh --allow-defmt-ids`), reviewed and landed with K-857 and K-858, not run on hardware; built; slice 5: hwtests 408 to 415 (K-870 to K-877) pending, nothing run on hardware; delta review finding D1, a malformed `set` body on an image without groups counting as host activity, is open as K-837) | `docs/proposals/motor-groups-proposal.md` |
| firmware built on another machine: source id in the saved-image key, one request zip and one images zip (`ks-fw build-request` / `build <request.zip>` / `import`), the same zips through the daemon with `ks-fw build --printer` (design 2026-12-14, accepted; slice 1a built (K-785): the source id, `ks-fw source-id`, key format 2, the vendored config moved out of `fw/`; slice 1b built (K-786): the two zips, `build-request`, `build` of a request, `import`, `flash` without cargo; slice 2a built (K-788): the daemon's `GET /api/firmware/request` and `PUT /api/firmware/images`; slice 2b built (K-789): `ks-fw build --printer`; the macOS check not built) | |
| TUI redesign: a standalone `ks-tui` (crate `kiseki-tui`) with the web UI's shell, seven tabs of panels with a zoomed advanced form, question lines, Ctrl-\ pressed twice as the emergency stop on its own connection, the web palette with colour fallbacks, optional terminal graphics; `ks tui` launches it (direction accepted 2026-12-16; K-908, plan K-PLAN-28, stages K-909 to K-915; stages 0, 1 and 2 built: above; stages 3 to 6 not built) | `docs/proposals/tui-proposal.md` |

## In progress

* **Web UI redesign** (K-842, `docs/proposals/web-ui-proposal.md`).
  Stage 0 (K-843) is built on its own branch (`web-ui-s0`), reviewed and
  fixed, not landed: Kiseki's tokens and the two schemes (Paper,
  Graphite) on Tailwind 4 without its reset, Bits UI and shadcn-svelte
  components in `web/src/lib/ui`, Lucide icons, Inter and JetBrains Mono
  bundled; the shell around the three pages: top bar with the state
  pill, a chip per heater, devices up, settings menu, log out and the
  emergency stop, the banner, tabs left, top or at the bottom below
  900 px; the shell's own connection (the control and calibration pages
  keep theirs). Component tests, a browser check of the stop
  (`web/scripts/estop-check.mjs`) and screenshots against a `--sim`
  daemon; not viewed on a real printer. `web/README.md`, the proposal's
  section 14.
  Stage 1 (K-844) is built on its own branch (`web-ui-s1`, stacked on
  `web-ui-s0`), not landed: one connection for the whole
  app (the Dashboard's panels and the calibration page on the shell's
  `App`); the layout document in `localStorage` with import and export;
  the Dashboard tab (`#/dashboard`, `#/control` leads there) as a grid
  on gridstack.js with the old control page's parts as eight panel
  types in a shared frame; edit mode (grid settings, the panel library,
  drag and resize, Reset, Cancel, Save). Component tests and browser
  checks (`web/scripts/estop-check.mjs`, `web/scripts/layout-check.mjs`)
  against a `--sim` daemon; not viewed on a real printer. The proposal's
  section 15. Reviewed; the fix round is in (a panel reads only objects
  its own want has been answered for, the banners never covered, one
  source of panel positions, failures kept per method, a refused Save
  reported, third-party notices in the build); not landed.
  Stage 2 part A (K-845) is built on its own branch (`web-ui-s2a`,
  stacked on `web-ui-s1`), not landed: the Job, Temperatures (with the
  chart), Live tune and Toolhead panels, each with a basic and an
  advanced view; the Dashboard first and the default tab with the
  mockup's arrangement; stage 1 layouts migrated; Monitor and
  Calibration loaded on demand. Reviewed, one fix round (one number
  parser for every field, presets validated and repaired, reasons shown
  without hover, controls gated on a live state). Component tests and
  the browser checks against `--sim` daemons; not viewed on a real
  printer. The proposal's section 16.
  Stage 2 part B (K-845) is built on its own branch (`web-ui-s2b`,
  stacked on `web-ui-s2a`), not landed, reviewed with one fix round
  (one confirmation pattern for every asking action, the slider lock
  relocking at the end of any touch, title priority in panel headers,
  light-scheme contrast; `confirm-check.mjs`): Console,
  Files, Objects, Macros and Machine rebuilt as panels with both views,
  a new Fans and outputs type, a confirmation setting per action and a
  touch slider lock in the settings dialog, the state pill and heater
  chip popovers, Recover in the fault banner. Component tests and the
  browser checks against `--sim` daemons; not viewed on a real printer.
  The proposal's section 17.
  Stage 3 (K-846) is built on its own branch (`web-ui-s3`, stacked on
  `web-ui-s2b`), not landed, reviewed with one fix round (a delta review
  of the stop follows): the Monitor page as eleven
  panel types sharing one feed per page and one time view per tab, the
  shipped Monitor and Calibrate tabs (layout version 3, stage 2 layouts
  migrated), Bed mesh and Input shaper panels, the calibration page as a
  panel, and `ks-printer replay` shown as a recording with the stop
  disabled (only on the monitor feed's own `mode: "replay"`; a `404`
  from `/api/auth` never disables the stop). Component tests and the browser checks against `--sim`
  daemons and a replay; not viewed on a real printer. The proposal's
  section 18.
  Stage 4 (K-847) is built on its own branch (`web-ui-s4`, stacked on
  `web-ui-s3`), not landed, in review: tabs the user makes (add with a
  starting grid, rename, icon, duplicate, move, delete; shipped tabs
  hidden, never deleted), panel sizes scaled to each tab's grid, one
  undoable edit session across tabs, layout export, import with a
  preview, restore; accents, density and reduced motion; keyboard
  shortcuts, none of which sends a request. Review fix round done
  (import merged at Apply, the save question in the page, Esc leaves
  the console line, no stored overlap, the stop's box fixed across
  densities). Component tests and the browser checks against `--sim`
  daemons and a replay; not viewed on a real printer. The proposal's
  section 19.
  Stage 5 (K-848) is built on its own branch (`web-ui-s5`, stacked on
  `web-ui-s4`), not landed: the phone pass of the shell, the grid and
  every panel (compact top bar, 44 px stop and controls on touch, safe
  areas, one column with phone heights, fold, up and down in edit mode,
  bottom sheets, tap readouts, tables scrolling inside), the Camera
  panel (an address the user gives, loaded without cookies; a plain
  load only by the user's choice in that browser, never from a layout;
  a failing snapshot camera retried with a backoff), the main chunk under
  500 kB (K-852), an accessibility pass (axe-core) and a consistency
  pass, a first-run hint; its fix round: the stop acts on a touch
  press's own pointerup (a tap that stops a fling), danger buttons and
  Recover no longer in the stop's red, 44 px top bar and banner targets,
  a compact fault banner on small screens, edit mode locked while the
  edit bar's chunk is missing. Viewed with phone emulation in Chromium
  against `--sim` daemons; not on a real phone, camera, Firefox or
  Safari. The proposal's section 20.

* **Driver table**. All four slices are
  built: the `socket-modules` build option from the steppers' socket
  modules (board mode: `firmware { socket-modules }`), motors no stepper
  uses left unused in the image, the per-motor table resolved and rendered
  by build.rs, and one driver task in the STM32 firmware that runs every
  driver job on the route the table gives (any mix of UART bus, lines and
  SPI drivers builds; SPI chip selects high and module-less comm pins
  pulled up from boot), every driver in the table gated from boot (socket
  modules and the Sovol Zero's Z line included; `kiseki/driver/attach`
  and the `SocketBusy` variants removed, `SCHEMA_HASH` changed, every image
  must be rebuilt), the simulator building the same table from the same
  options. The Trident's Manta image has a new build hash (its parked
  M6..M8 are hardware test 346, not run); the one task is hardware tests
  354 and 355, gated from boot hardware tests 357 and 358, not run.
  `firmware { comm-pin-idle }` (slice 2b) sets the idle state of
  module-less comm pins (hardware test 356, not run). Slice 4 (docs
  sweep, hwtests rewritten to build their images with the drivers they
  need) is done.
* **Precisely timed step output.** On the STM32G0 it is an experimental
  build option ([chapter 6](06-step-output-and-drivers.md)) that has been
  measured on the SKR on a bench with the drivers off (hardware tests 171,
  172). Burst output is the default. No motor has been driven with timed
  steps. A third G0 mechanism, precise-ring
  (K-736: every motor's steps merged
  in the motion tick into one time-ordered ring of BSRR writes, played by
  a minimal compare interrupt), has its merger, ring, player and cost
  model in `kiseki-fw-support` `step_event_ring` (host-tested), the
  simulator back end (`SimStepOutput::PreciseRing`, end to end on the
  Ender 3 config in virtual time: moves, homing, a print, a late player,
  halt, lock-out) and the G0 firmware (`step-output "precise-ring"`,
  `fw/kiseki-fw-stm32/src/precise_ring.rs`; images for the SKR, its
  bench and the EBB36 build in the checks); EXPERIMENTAL, never run on
  hardware (slice 3: hwtests 390 to 392). The same output builds for the
  STM32H7 at a 10 kHz tick (K-764, K-774; the Sovol Zero main board and
  the Octopus H723), never run on hardware (hwtests 394 to 396). On the STM32H7, `precise-dma` (DMA playback of per-port BSRR
  rings, K-643) has its renderer
  (`kiseki-fw-support` `step_ring`, host-tested) and the simulator back end
  (`SimStepOutput::PreciseDma`, end to end on the Sovol Zero config in
  virtual time: moves, homing, halt, lock-out, the dead-man gate, a
  stopped stream, late ticks; K-645) and its firmware (`step-output
  "precise-dma"`, `precise_dma.rs`: TIM5 pacing, the TIM8 dead-man gate,
  DMA1 rings; K-650): the Zero main and Octopus H723 images build. On the
  Zero's main board (crankyfrank, 2026-12-11, K-659) the bench hardware
  tests 374 to 376 ran with the drivers released, except for one test
  with real Y moves: pulse widths, the slot grid, DIR setup and hold, and
  exact counts held; the dead-man gate, lock-out, panic, bootloader and
  cold boot behaved as designed; the Z socket line had no errors during
  playback. Not measured: X across rings, and the probe steps. The
  advertised 25 steps per tick tripped the overrun guard (about 20 with
  three motors); K-660 reworked the fill (per step the four ring accesses and
  two reloads of stack arguments, no division in the fill path) and fitted the cost model to that
  bench. Hardware test 380 (K-671) measured the reworked fill on the Zero
  (about 44 cycles per step per motor) and K-703 refitted `H7_DMA_COST`
  to it; reversing streams above 21 steps per tick ran late, so the limit
  is now the reversal rule's (K-702, user decision 2026-12-12): 21 on the
  Zero (X has DIR and STEP on different ports), 24 on a board without
  such a motor. The Zero's config uses `precise-dma`, and the owner has
  printed with it (an early X/Y shift, K-673, was host-side queue
  underruns, fixed by K-699); the formal comparison with burst is
  hardware tests 377 and 378, the normal image at 21 hardware test 387,
  eight motors on the Octopus H723 (never run) hardware test 388. How it
  works: [chapter 6a](06a-dma-step-output.md). Every H7 image (H723, H750) links
  its stack and the motion tick's statics (`motion::MOTION`, `MOTION_CTX`,
  `SHARED`) in the single-cycle DTCM instead of the uncached AXI SRAM,
  with every DMA buffer, the task pool and the Katapult slot left in the
  AXI SRAM (K-665, `fw/README.md` "H7 memory"; `fw/check-h7-ram.sh`
  checks each image); built, not run on hardware: the tick cost before
  and after is hardware test 383 (Zero), boot and the DMA users on an H723
  hardware test 384. Hardware test 380 already ran on the DTCM layout.

## Known open problems

These are the bugs and gaps that have a bean, most relevant first.
`beans list` shows everything; most open beans are planned work, not
defects.

| bean | problem |
|---|---|
| ksk-l9ro, ksk-ga4u | the G0 burst tick: a cheaper `emit` and a total step budget per tick remain open (the bench runs 188 and 189 ran clean but never exercised the two-burst path or the reversal-tick term) |
| ksk-4h5c | the fast unshaped Sovol Zero simulation holds 77 ms instead of 100 ms of queued motion (the speed limiter's lag) |
| ksk-l02j | clock-rate estimates on the SKR disagree between runs more than expected (probably the fixed-period phase lock of ksk-23tv; the dither is built, not re-measured on the SKR) |
| ksk-zp13 | no addressable-LED driver on the H723 |
| ksk-8mye | lowering the queue's pending limit below 250 ms breaks the 100 ms queued-time guarantee on CAN; cause not traced |
| ksk-38qu | a trigger after a triggered move's wait loop ended could reach a motor device already disarmed (`StopUnconfirmed`); fixed on the simulator (the sensor device is disarmed first), hardware confirmation open |
| ksk-y5oo | the Eddy USB's clock model is 2 to 5 times less certain than the SKR's (the old estimator's median-excess term inflated a wide round-trip spread; not re-measured with the ksk-23tv model) |
| ksk-1afb | residual shutdown and halt races in `ks-printer` |
| ksk-tx09 | unbounded clock waits inside Embassy's init can keep the link down on a chip fault |
| ksk-k1u0 | the EBB36 image with the eddy probe bus no longer fits the Katapult region (60 B over) |
| ksk-ppyp | periodic topics (thermal reports, sensor batches) can starve under a flood of requests |
| ksk-jlm3 | no output is bound to the thermal power cut-off: a shorted heater switch cannot be disconnected |
| ksk-jtlj (K-97) | no stack high-water mark; on the G0 no overflow guard either (the STM32F103 links its stack below the statics, so an overflow faults into the HardFault handler, K-618, when its first write below the SRAM lands in the 2032 reserved bytes, which `fw/check-stack-frames.sh` keeps every frame small enough for; not run on hardware, hwtest 363; the STM32H7 links it at the bottom of the DTCM, above 896 KiB of reserved space, K-665; not run on hardware, hwtest 383) |
| blt-svab | a driver that resets alone (motor supply dip) is still believed configured; nothing polls its status |
| blt-yumy | link-delay asymmetry biases the clock model and is unmeasured on real links |
| ksk-7q0o | virtual time cannot model a slow host |
| ksk-bzol | a device that resets mid-session is not re-discovered on CAN by `recover` |
| ksk-rm47, ksk-no9u, ksk-19g5, ksk-fqp8 | Octopus: no F4 family; H723 has no CAN, no probe bus, and only four heaters, fans and thermistors |
| ksk-ve3r follow-ups | Sovol Zero toolhead: an F103xB (K-549; package and DEV_ID not read; 5.5 to 6.6 KiB of stack, below the statics so an overflow faults (K-618); its depth analysed from the disassembly, boot and steady state, K-615, fw/README.md "Boot stack"), board file has the stock setup's pins but no status LED (ksk-fxtx); F1 has no hardware PWM or UART driver bus (K-552) yet, its extruder's line is built (K-639); its I2C2 eddy probe bus is built (K-553, DMA shared with the LIS2DW12) and the Zero config's eddy probe node is built (K-608); USB link: follow-up ksk-pirk (exclusive with CAN) |

## Documents that disagree with the code

None known.

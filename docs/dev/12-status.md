# 12. Where things stand

This chapter states plainly what has run on real hardware, what has run only
on the simulator, and which problems are known. It is a snapshot of `main`
at the time of writing (last updated 2026-12-03); the sources are
the hwtest beans (`beans list -S hwtest`), the other beans in
`.beans/` and the code. For decisions and their status see
[`docs/decisions.md`](../decisions.md).

## The short version

* **Simulator:** a whole printer runs end to end: bring-up from a config,
  homing (switch, sensorless, eddy probe), continuous motion with lookahead,
  extrusion, heated prints, print jobs with pause and cancel, Z tilt, bed
  mesh, input shaping and pressure advance, telemetry and the monitor, the
  host daemon (slices 1 to 3b, eddy calibration) with its one-shot modes,
  its CLI client and console and the web control and calibration pages,
  and the firmware build and flash tool (`cargo build-fw`, `--flash`
  against simulated bootloaders), extended G-code macros in the printer
  config with the pressure-advance tower (`docs/user/12-macros.md`;
  hwtest 258) and the ringing and shaper towers (hwtests 287, 288).
* **Hardware:** the SKR Mini E3 V3.0 in an Ender 3 and a BTT Eddy USB
  (RP2040) on the same printer. Session of 2026-11-30
  (then `ender3-hwtest.kdl`; the session configs are merged into
  `configs/printers/ender3-skr-mini-eddy.kdl` since 2026-12-03): two fans on hardware PWM, both
  thermistors, the TMC2209s over UART, X/Y/Z holding, X and Y moved and
  homed, a 40 mm XY square from G-code. Sessions of 2026-12-02
  (`ender3-heat-hwtest.kdl`, `ender3-eddy-usb-hwtest.kdl`): the watchdog
  does not survive the reset into Katapult, Kiseki's Katapult client and
  RP2040 ROM client flashed the boards, hotend held at 200 °C and bed at
  60 °C on bang-bang, the extruder direction fixed and 100 mm of filament
  fed exact, Z moved, the eddy probe calibrated and Z homed by it through
  the host relay (60 of 60 with the stepped approach after two fixes); the
  eddy calibration and Z homing ran through the daemon. Session of
  2026-12-03: the daemon's emergency stop, link loss and reconnect,
  shutdown and kill, and the systemd unit.
  **Simple G-code files (a square, a cube) have printed on it without issues**,
  as daemon print jobs, with the client, console, TUI, web pages, one-shot
  commands, live G-code offset, force-move, fans and LEDs in use.
* The EBB36 (CAN) and Octopus H723 firmware images build but have never
  run.

## What has run on hardware

The SKR Mini E3 V3.0 (STM32G0B1) over USB and, from 2026-12-02, the BTT
Eddy USB (RP2040) over USB. Each hwtest bean records its observations in
"Result" paragraphs; the bench measurements ran with drivers held off,
the sessions of 2026-11-30 and 2026-12-02 with normal images in the
Ender 3.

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
| RP2040 ROM flash through `cargo build-fw --flash` | from BOOTSEL and through the running image's reboot request: 408 pages written and read back, came back under its id | 233, 234 |
| eddy calibration and Z homing by the probe through the host relay | 51-point calibration through the daemon, fit RMS 0.0025 mm; homing with the stepped approach (the continuous approach of ksk-k3gr is simulator only) 40 of 40 at 3 mm/s and 20 of 20 at 5 mm/s after the per-device clock limit and the at-rest stop fix (ksk-94fx); no latency or overshoot figures | 96, 216 |
| the daemon against real devices | enable, home X/Y, X/Y and Z moves from console G-code | 197 |
| the daemon: bring-up and an absent device | idle 0.45 s after start with both devices; an absent device (a wrong id in the config, not a pulled cable) leaves `no-device` with one logged error | 196 |
| the daemon: emergency stop | `kiseki-cli estop` during a move: about 10.5 ms for the whole client call, 3 ms from request to fault in the event log; the toolhead stopped where it was, motors kept enabled; latched until recover | 198 |
| the daemon: USB link lost (unbind, not a pulled cable) | faulted 0.27 s after the loss when idle, 0.03 s mid-move; motion stopped at the loss; the board released its motors by itself (HostLost); `reconnect` back to idle in 0.39 s | 199 |
| the daemon: shutdown and kill | SIGTERM: exit in 0.1 s, motors released; SIGKILL: the board released its motors between 4.8 and 5.1 s; an emergency stop stays latched across a restart; the heater part not run | 200 |
| the daemon as a systemd user unit | idle after start, stop in 0.15 s with drivers released and the socket removed | 201 |
| printing | simple G-code files (a square, a cube) printed without issues as daemon print jobs: heated, extruding while moving, fans (`M106`, bound fans) and LEDs on; uploads, files, the job journal, console lines during a print and the web pages in use. Reported by the user; the individual tests carry no recorded results yet | 62 to 68, 179 to 181, 225, 226 |
| host programs on the printer | `kiseki-cli` client commands, `console` and `tui`; `kiseki-printer` one-shot `run`, `exec`, `check`; the live G-code offset; force-move. Reported by the user; no results recorded yet | 240, 251 to 255 |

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
| Octopus H723: everything (socket lines timed by DMA, reads during motion: 283, 284; 124, 129, 131 scrapped by that change) | not run | 74, 106 to 131, 283, 284 |
| Manta M8P V2.0 (the Trident's main board): board facts before power-up, first boot, socket lines on every socket and reads during motion (285) | not run; the image builds (H723 thermistors on ADC1, ksk-eipv; readings: hwtest 272) | 270, 271, 272, 285 |
| Trident host (Raspberry Pi CM5): host programs cross-built for aarch64 and deployed by `scripts/deploy.sh`; `--help` runs there, nothing has talked to a board from it | not run | 267 |
| two-device printers, sensorless homing (with its homing current: 275; the `STALLGUARD_TUNE` threshold helper on a shared driver UART: 281, on the Trident's socket-line modules: 286), Z tilt, bed mesh (adaptive: 278, 279) | not run | 132 to 147, 275, 278, 279, 281, 286 |
| clock model on the Trident host (ksk-23tv): fit over the lowest-RTT samples, every sample instant dithered by 0 to 1 ms (also the queue's samples during a print), gap and wander terms, break test; the old model's 0.65 to 1.1 ms figure refused every enable there (blocking 137, 138, 275) | not run; replayed on traces recorded on the Trident (at most 266 / 326 µs, limit 350) and simulated on a 1 ms frame-locked link, idle and printing | 280 |
| input shaping, pressure advance (also changed inside a run) | not run | 176 to 178, 257 |
| Eddy USB: the remaining checks (probe-board `eddy-probe from=`, bus settings at run time, `--uf2-dir`) | not run | 190, 192, 194, 195, 235, 245, 246 |
| host daemon against real devices: a pulled cable and the retry after plugging in, reload, a daemon killed mid-print, eddy calibration session rules, `heater calibrate` | not run | 220, 221, 225, 241 to 244, 252 |
| device ownership locks, host liveness, bring-up refusal making boards safe | not run | 224, 227, 228 |
| `cargo build-fw --flash`: probe-rs, Katapult over USB and CAN (the Katapult client itself flashed the SKR in test 45) | not run | 229 to 232, 236 to 238 |
| `cargo build-fw --flash --elf`: a prebuilt image flashed on the printer host, its embedded build hash checked against the config first | not run | 268 |
| image's build options checked at connect | not run | 223 |
| overrun guard, boot checks, lock-outs, logger flood on purpose-built test images | not run | 149, 154, 156, 157, 168 |

## Firmware images

Measured 2026-11-29 with `arm-none-eabi-size` (flash used = text + data);
the current figures and budgets are in [`fw/README.md`](../../fw/README.md)
"Size". Every link fails above its size budget (85 % by default). The RP2040
image is built by `cargo build-fw btt-eddy-usb --board` (with a UF2 file).

Since ksk-npum every image must be rebuilt: the build hash now always
includes the logging setting (`log`), so an image built before is refused
by its printer config until it is rebuilt and reflashed (the SKR and the
Eddy USB on the Ender 3 included).

| image | command | flash used | of |
|---|---|---|---|
| SKR Mini E3 V3.0, USB | `cargo build-fw btt-skr-mini-e3-v3.0 --board` | 129 500 B (ksk-npum, 2026-12-05) | 504 KiB (25 %) |
| SKR Mini E3 V3.0, probe on EXP1 | `cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"' --config-node 'eddy-probe "p" bus="b" {}'` | 160 444 B (ksk-i5di) | 504 KiB |
| SKR Mini E3 V3.0, bench image | `cargo build-fw btt-skr-mini-e3-v3.0 --board --features bench-stream` | 152 872 B | 504 KiB |
| EBB36, CAN | `cargo build-fw btt-ebb36-v1.2 --board` | 88 668 B, logging off (ksk-npum) | 120 KiB (72 %) |
| EBB36, USB | `cargo build-fw btt-ebb36-v1.2 --board --config-node 'link "usb"'` | 85 880 B, logging off | 120 KiB (70 %) |
| EBB36, CAN, logging on (debug image) | `cargo build-fw btt-ebb36-v1.2 --board --config-node 'firmware { log #true }'` | 104 848 B | 120 KiB (85 %, not held to the budget: PROPOSED) |
| EBB36, CAN, eddy probe | `cargo build-fw btt-ebb36-v1.2 --board --config-node 'i2c-bus "b" scl="main:I2C.3" sda="main:I2C.4"' --config-node 'eddy-probe "p" bus="b" {}'` | 104 192 B, logging off (ksk-npum) | 120 KiB (85 %; listed exception, ksk-k1u0) |
| Octopus V1.1 H723, USB | `cargo build-fw btt-octopus-v1.1-h723 --board` | 139 812 B, logging on (ksk-exc3, 2026-12-06) | 384 KiB, the chip's flash after Katapult's offset (35.6 %) |

## Implemented

Tested on the simulator. The two tables above say which of these have also
run on hardware.

| subject | chapter | reference |
|---|---|---|
| protocol over in-memory links, ptys and virtual CAN; CAN discovery | 3 | `docs/protocol.md` |
| bit-exact streaming, credit, faults | 3, 4 | `docs/motion.md` |
| print-time queue with lookahead, extruder as a motion axis | 4, 9 | `docs/host-architecture.md` |
| cartesian and CoreXY kinematics | 4 | `kinematics.rs` |
| TMC2209 socket lines (H723: Octopus, Manta) timed by DMA, no masked software UART: register reads during motion, homing and probing; the decoder host-tested against a simulated line and chip, the device rule in fw-core and the simulator (hardware tests 283 to 285) | 6 | `docs/tmc2209.md` "Socket lines" |
| triggered stops, local and relayed; homing; sensorless homing; the `STALLGUARD_TUNE` helper on a shared UART and on socket lines (Trident, CoreXY X and Y; hardware tests 281, 286) | 8 | `docs/triggered-stops.md` |
| eddy probe: mesh by static readings (calibration and Z homing have run on hardware, 96 and 216, see above) | 8 | `docs/eddy-probe.md` |
| Z tilt, bed mesh; mesh over part of the region (`MESH_MIN`/`MESH_MAX`, `ADAPTIVE=1` from the job file's extents read ahead; hardware tests 278, 279) | 8 | `docs/host-architecture.md` "Region of a run" |
| input shaping (zv, mzv, zvd), pressure advance | 4, 9 | `docs/host-architecture.md` "Input shaping and pressure advance" (hardware tests 176 to 178) |
| thermal control and device-side safety | 7 | `docs/thermal.md` |
| addressable LEDs (neopixel): timer + DMA driver on the G0, chunked frames, simulated chain | 7 | `docs/thermal.md` "Addressable LEDs" (hardware tests 182 to 184) |
| print jobs, telemetry, monitor, web UI (print jobs and the web pages have run on hardware) | 9 | `docs/monitor.md` |
| fans tied to motor enable, temperature sensors, cooling fans, single-colour LEDs | 7 | `docs/thermal.md` "Bound fans", "LEDs" |
| cubic segments for dense stretches | 4 | `docs/motion.md` "Cubic fit of dense stretches" |
| RP2040 probe-only device (Eddy USB): Z homing through the host relay (hardware: 216, stepped approach; the continuous approach is simulator only) | 5, 8 | `docs/rp2040.md` |
| firmware build tool (`cargo build-fw`): options from a board or a printer config, options in the build hash | 11 | `docs/firmware-build-proposal.md` |
| one host process per device (lock files), host liveness (reads never restart the host-loss timer) | 3, 9 | `docs/daemon-proposal.md` section 13, `docs/protocol.md` "Host liveness" (hardware tests 227, 228) |
| firmware flash step (`cargo build-fw --flash`): probe-rs, Katapult over USB and over CAN, RP2040 ROM bootloader (PICOBOOT and `--uf2-dir`); the RP2040 path (233, 234) and the Katapult-over-USB client (45) have run on hardware, the rest on the simulator and fakes only (hardware tests 229 to 232, 235 to 238) | 11 | `docs/firmware-flash-proposal.md` |
| board mode as an in-memory config (`--config-node`), board-level `eddy-probe` named by `from=`, I2C bus speed and pull-ups set at run time (hardware tests 245, 246) | 11 | `docs/board-mode-config-proposal.md` |
| host daemon slice 1: API on a Unix socket and loopback WebSocket, console, one print job, emergency stop, `kiseki-cli`, web `#/control` (no authentication) | 9 | `docs/daemon-proposal.md` section 12 |
| host daemon slice 2: real devices from the config, retry in `no-device`, `session.reconnect` after a lost link (run on hardware 2026-12-03, tests 196 to 201) | 9 | `docs/daemon-proposal.md` section 13 |
| host daemon slice 2b: `config.reload` and SIGHUP, `machine.abort`, `queue.clear`, `log.get` (simulator only; hardware tests 220, 221) | 9 | `docs/daemon-proposal.md` section 14 |
| host daemon slice 3a: upload (`PUT /api/files/NAME`), `files.delete`, job journal with the `interrupted` last job after a restart, file requests off the intake, server threads joined; web Files panel (hardware test 225) | 9 | `docs/daemon-proposal.md` section 15 |
| host daemon slice 3b: console lines during a print and while paused, under an allow-list (hardware test 226) | 9 | `docs/daemon-proposal.md` section 16 |
| host binaries: `kiseki-printer` one-shot `check`/`run`/`print`/`exec`/`exec --file` through the daemon core, `gcode.batch`, the API reaching the standalone `machine` prompt (endstops, heater calibration, probe-at, mesh, sensors, LEDs, progress events), `kiseki-cli` as the daemon's client with `console`, the device tool `kiseki-device` (hardware tests 251 to 254) | 9 | `docs/binaries-proposal.md` sections 15 to 19 |
| host binaries slice 6: the standalone `kiseki-cli --config` path removed (refused with a hint); gap round and fix round: SocketCAN always built on Linux (no `socketcan` feature), eddy poll timing in `eddy.status`, thermal warnings as `warn` events (simulator only) | 9 | `docs/binaries-proposal.md` section 24 |
| eddy calibration through the daemon (`eddy.*`, `kiseki-cli eddy`, web `#/calibration`), force-move replacing the jog, probe homing from any height (hardware tests 239 to 244) | 8, 9 | `docs/eddy-calibration-daemon-proposal.md` |
| builtin heater commands `SET_HEATER_TEMPERATURE`, `TEMPERATURE_WAIT` (passive range wait on a sensor or a heater's thermistor), `TURN_OFF_HEATERS` (every heater off, queued targets cut off) from the console and in jobs (hardware tests 259 to 261) | 7, 9 | `docs/std-heater-macros-proposal.md` |
| `SET_VELOCITY_LIMIT`: toolhead limits for later moves, capped at the config, reset per job | 9 | `docs/host-architecture.md` |
| resonance slice 1a: input shapers changed by a job restored at its end on every path; macro names for the toolhead and kinematics limits, the last move's cruise speed and the shapers (simulator only; host logic, no hardware test) | 9 | `docs/resonance-measurement-proposal.md` section 2.5 |
| resonance slice 1b: `RINGING_TOWER`, `RINGING_RESULT` and `SHAPER_TOWER` config macros in the Ender 3 and Trident configs (simulator only, never printed; hwtests 287, 288) | 9 | `docs/resonance-measurement-proposal.md` section 2.6, `docs/user/12-macros.md` "Ringing tower" |
| `G2`/`G3` arcs in the XY plane (I/J and R, full circles, helix), cut into chords within 0.01 mm and queued as `G1` moves (simulator only; host geometry, no hardware test) | 9 | `docs/user/07-supported-gcode.md` "Arcs" |
| firmware retraction: `G10`/`G11` from the extruder's `retraction` settings, optional z-hop, as extrude-only and Z-only moves through the queue (hardware test 276) | 9 | `docs/config.md` "Firmware retraction" |
| live G-code offset: `SET_GCODE_OFFSET`, `gcode_offset.set`/`adjust`, `kiseki-cli offset`, web Z buttons (hardware test 255) | 9 | `docs/gcode-offset-proposal.md` |
| exclude object, slice 1 (G-code layer): `EXCLUDE_OBJECT_DEFINE`/`_START`/`_END` built-ins, `EXCLUDE_OBJECT` from the console, files and macros, skipped moves with the file's position, E and retraction tracked, rejoin with the retraction balance (`exclude-object { retraction-correction #false }` turns the replay off, ksk-iro8); checked against OrcaSlicer output (simulator only) | 9 | `docs/exclude-object-proposal.md` section 14 |
| exclude object, slice 2: `job.objects`, `job.exclude_object`, `current_object`/`excluded_objects`/`object_count` in the job and `last_job`, event lines, `kiseki-cli objects`/`exclude NAME`, job identifier `id`/`job` binding an exclusion to its job (ksk-6b6k) (simulator only; hwtest 282) | 9 | `docs/exclude-object-proposal.md` section 15 |
| exclude object, slice 3: Objects panel on `#/control` (plate in bed coordinates, outlines or centre dots, current and excluded states, list fallback, select and confirm, one `job.exclude_object` with the job identifier); component tests only, not viewed in a browser (simulator only; hwtest 282) | 9 | `docs/exclude-object-proposal.md` section 16 |
| `kiseki-cli console` with its own line editor (history, completion, output above the prompt) and the full-screen `kiseki-cli tui` | 9 | `docs/binaries-proposal.md` section 25 |
| printer diagnostics in the state document (clock figures, driver release, heater control and ADC resolution, forced fans, motor-frame position, mesh correction, microsteps, link counters, simulated toolhead and CAN bus; never a push by themselves) and the heater hold summary in batch statistics and job ends; `kiseki-cli status/temps --verbose` (hardware tests 038, 065, 145, 146, 180) | 9 | `docs/daemon-proposal.md` section 17 |

## Design only

| subject | document |
|---|---|
| host daemon slices 4 and 5 (tokens, extensions), object model | `docs/daemon-proposal.md`, `docs/host-architecture.md`, `docs/extensions-and-api.md` |
| Python extensions | `docs/extensions-and-api.md` |
| CAN stop broadcast | `docs/triggered-stops.md` |
| housekeeping in its own interrupt (contexts step 4), dual-core | `docs/firmware-contexts-proposal.md` |
| config overlays, conditionals | `docs/config.md` |
| extensions slices 2 to 5 (Python, sessions) | `docs/extensions-proposal.md` |

## In progress

* **Precisely timed step output** (bean ksk-3kkc, completed as an
  experimental option). Design
  `docs/step-timing-proposal.md`; on the STM32G0 it is an experimental build
  option (`KISEKI_STEP_OUTPUT=timed`, chapter 6), measured on the SKR on the
  bench with drivers off (queue entries 171, 172); burst output is the
  default. No motor has been driven with it.

## Known open problems

Bugs and gaps with a bean, most relevant first. `beans list` has the full
set; there are about 150 open items, most of them planned work and not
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
| ksk-1afb | residual shutdown and halt races in `kiseki-printer` |
| ksk-tx09 | unbounded clock waits inside Embassy's init can keep the link down on a chip fault |
| ksk-k1u0 | the EBB36 image with the eddy probe bus no longer fits the Katapult region (60 B over) |
| ksk-ppyp | periodic topics (thermal reports, sensor batches) can starve under a flood of requests |
| ksk-jlm3 | no output is bound to the thermal power cut-off: a shorted heater switch cannot be disconnected |
| ksk-jtlj | no stack high-water mark or overflow guard in the firmware |
| blt-svab | a driver that resets alone (motor supply dip) is still believed configured; nothing polls its status |
| blt-yumy | link-delay asymmetry biases the clock model and is unmeasured on real links |
| ksk-7q0o | virtual time cannot model a slow host |
| ksk-bzol | a device that resets mid-session is not re-discovered on CAN by `recover` |
| ksk-rm47, ksk-no9u, ksk-19g5, ksk-fqp8 | Octopus: no F4 family; H723 has no CAN, no probe bus, and only four heaters, fans and thermistors |

## Documents that disagree with the code

None known. The eleven disagreements found while writing these guides
(bean ksk-uzlr) were fixed in the documents (bean ksk-uf92); the guides
were brought up to date with `main` again on 2026-12-02 and on
2026-12-03 (host binaries, recent hardware results).

# 12. Where things stand

This chapter states plainly what has run on real hardware, what has run only
on the simulator, and which problems are known. It is a snapshot of `main`
at the time of writing (2026-11-29); the sources are
[`docs/hardware-test-queue.md`](../hardware-test-queue.md), the beans in
`.beans/` and the code. For decisions and their status see
[`docs/decisions.md`](../decisions.md).

## The short version

* **Simulator:** a whole printer runs end to end: bring-up from a config,
  homing (switch, sensorless, eddy probe), continuous motion with lookahead,
  extrusion, heated prints, print jobs with pause and cancel, Z tilt, bed
  mesh, telemetry and the monitor.
* **Hardware:** one board, the SKR Mini E3 V3.0, has been flashed and talked
  to over USB, and its motion tick has been measured with a special image
  that cannot move motors. **No motor has been driven, no heater has been
  switched, nothing has been homed and nothing has been printed.**
* The EBB36 (CAN) and Octopus H723 firmware images build but have never run.

## What has run on hardware

All on the SKR Mini E3 V3.0 (STM32G0B1) over USB. No entry of the hardware
test queue is ticked as passed; the queue records these observations inside
its entries.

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

Two real defects were found this way and fixed:

* **The motion interrupt starved thread mode** (ksk-sta8, ksk-2823). The
  first image's SysTick body took longer than its period, so USB never
  enumerated. This led to the idle-cost work, the split of the tick into a
  fast path plus one chore, and the overrun guard.
* **Lost replies under load** (ksk-t9n3). With four motors streaming, the
  device's transmit queue overflowed and dropped replies; the host matched
  replies by sequence number alone and miscounted credit. This led to the
  reply reserve, back-pressure on requests and in-order reply matching
  (chapter 3).

## What has not run on hardware

Everything else. In particular:

| area | state | queue entries |
|---|---|---|
| STEP, DIR and ENABLE signals on an analyser; a motor moving | not run | 13 to 15, 31, 38, 62 |
| step rate at the limit | swept at 20 kHz (#73: one motor 14, two 7, three 2, four none); G0 burst tick lowered to 10 kHz; #186 lost ticks with four motors reversing at 14 (ksk-dphk: two-burst catch-up tick, scheduled due rule, SKR limit 12), re-run owed | 69 to 73, 186, 188, 189 |
| TMC2209 over UART | not run | 27 to 30, 35, 37 |
| inputs, endstops, homing, relayed stops | not run | 23 to 25, 32 to 34, 39 |
| host-loss release, signals, watchdog | not run | 40 to 46 |
| heaters, thermistors, fans | not run; default images cannot heat (no watchdog) | 51 to 61 |
| a print | not run | 62 to 68 |
| EBB36: boot, CAN link, discovery, Katapult over CAN | not run | 75 to 89 |
| eddy probe | not run | 90 to 105 |
| Octopus H723: everything | not run | 74, 106 to 131 |
| two-device printers, sensorless homing, Z tilt, bed mesh | not run | 132 to 147 |
| input shaping, pressure advance | not run | 176 to 178 |
| overrun guard, boot checks, lock-outs, logger flood on purpose-built test images | not run | 149, 154, 156, 157, 168 |

## Firmware images

Built while writing this guide, from `main`, with `arm-none-eabi-size`
(flash used = text + data):

| image | command | flash used | of |
|---|---|---|---|
| SKR Mini E3 V3.0, USB | `cargo build-fw btt-skr-mini-e3-v3.0 --board` | 147 096 B | 504 KiB (29 %) |
| SKR Mini E3 V3.0, probe on EXP1 | `cargo build-fw btt-skr-mini-e3-v3.0 --board --eddy-probe EXP1.4,EXP1.5` | 147 088 B | 504 KiB |
| SKR Mini E3 V3.0, bench image | `cargo build-fw btt-skr-mini-e3-v3.0 --board --features bench-stream` | 152 872 B | 504 KiB |
| EBB36, CAN | `cargo build-fw btt-ebb36-v1.2 --board` | 102 988 B | 120 KiB (84 %) |
| EBB36, USB | `cargo build-fw btt-ebb36-v1.2 --board --link usb` | 101 232 B | 120 KiB (82 %) |
| EBB36, CAN, eddy probe | `cargo build-fw btt-ebb36-v1.2 --board --eddy-probe I2C.3,I2C.4` | 115 360 B | 120 KiB (94 %; budget off) |
| Octopus V1.1 H723, USB | `cargo build-fw btt-octopus-v1.1-h723 --board` | 136 572 B | 384 KiB (35 %) |

## Implemented, simulator only

| subject | chapter | reference |
|---|---|---|
| protocol over in-memory links, ptys and virtual CAN; CAN discovery | 3 | `docs/protocol.md` |
| bit-exact streaming, credit, faults | 3, 4 | `docs/motion.md` |
| print-time queue with lookahead, extruder as a motion axis | 4, 9 | `docs/host-architecture.md` |
| cartesian and CoreXY kinematics | 4 | `kinematics.rs` |
| triggered stops, local and relayed; homing; sensorless homing | 8 | `docs/triggered-stops.md` |
| eddy probe: calibration, Z homing, mesh by static readings | 8 | `docs/eddy-probe.md` |
| Z tilt, bed mesh | 8 | `docs/host-architecture.md` |
| input shaping (zv, mzv, zvd), pressure advance | 4, 9 | `docs/host-architecture.md` "Input shaping and pressure advance" (hardware tests 176 to 178) |
| thermal control and device-side safety | 7 | `docs/thermal.md` |
| addressable LEDs (neopixel): timer + DMA driver on the G0, chunked frames, simulated chain | 7 | `docs/thermal.md` "Addressable LEDs" (hardware tests 182 to 184) |
| print jobs, telemetry, monitor, web UI | 9 | `docs/monitor.md` |
| firmware flash step (`cargo build-fw --flash`): probe-rs, Katapult over USB, RP2040 ROM bootloader (PICOBOOT and `--uf2-dir`); simulator and fakes only (hardware tests 231 to 235) | 11 | `docs/firmware-flash-proposal.md` |
| host daemon slice 1: API on a Unix socket and loopback WebSocket, console, one print job, emergency stop, `kiseki-cli --daemon`, web `#/control` (no authentication) | 9 | `docs/daemon-proposal.md` section 12 |
| host daemon slice 2: real devices from the config, retry in `no-device`, `session.reconnect` after a lost link (simulator and pty only; hardware tests 196 to 201) | 9 | `docs/daemon-proposal.md` section 13 |
| host daemon slice 2b: `config.reload` and SIGHUP, `machine.abort`, `queue.clear`, `log.get` (simulator only; hardware tests 220, 221) | 9 | `docs/daemon-proposal.md` section 14 |
| host daemon slice 3a: upload (`PUT /api/files/NAME`), `files.delete`, job journal with the `interrupted` last job after a restart, file requests off the intake, server threads joined; web Files panel (simulator and real sockets only; hardware test 225) | 9 | `docs/daemon-proposal.md` section 15 |

## Design only

| subject | document |
|---|---|
| host daemon slices 3b to 5 (console during a print, tokens), object model, extensions | `docs/daemon-proposal.md`, `docs/host-architecture.md`, `docs/extensions-and-api.md` |
| Python extensions | `docs/extensions-and-api.md` |
| CAN stop broadcast | `docs/triggered-stops.md` |
| housekeeping in its own interrupt (contexts step 4), dual-core | `docs/firmware-contexts-proposal.md` |
| config overlays, conditionals, macros | `docs/config.md` |

## In progress

* **Precisely timed step output** (bean ksk-3kkc). Design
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
| ksk-afus | at 20 kHz four motors on the SKR Mini could not step on every tick (hardware test #73); the G0 burst tick is now 10 kHz (user decision 2026-11-30) with a limit from the fitted cost model (SKR 14, EBB36 25), to be confirmed on the bench (#186); ksk-l9ro (cheaper `emit`) and ksk-ga4u (total step budget, kept for future consideration) remain |
| ksk-2823 | motion tick cost on the G0: idle cost cut and guarded, but ticks over the period still occur with four motors streaming (647 of 1.18 million on one run) |
| ksk-8mye | lowering the queue's pending limit below 250 ms breaks the 100 ms queued-time guarantee on CAN; cause not traced |
| ksk-dxqj | homing reports "did not trigger" and stays `Ready` when the device was halted from outside mid-approach |
| ksk-tx09 | unbounded clock waits inside Embassy's init can keep the link down on a chip fault |
| ksk-01vg | the EBB36 image with the eddy probe is at 94 % of flash with its size budget switched off |
| ksk-ppyp | periodic topics (thermal reports, sensor batches) can starve under a flood of requests |
| ksk-jlm3 | no output is bound to the thermal power cut-off: a shorted heater switch cannot be disconnected |
| ksk-jtlj | no stack high-water mark or overflow guard in the firmware |
| blt-svab | a driver that resets alone (motor supply dip) is still believed configured; nothing polls its status |
| blt-yumy | link-delay asymmetry biases the clock model and is unmeasured on real links |
| ksk-7q0o | virtual time cannot model a slow host |
| ksk-bzol | a device that resets mid-session is not re-discovered on CAN by `recover` |
| ksk-rm47, ksk-no9u, ksk-19g5, ksk-fqp8 | Octopus: no F4 family; H723 has no CAN, no probe bus, and only four heaters, fans and thermistors |
| hardware test 45 | whether resetting into Katapult stops a running watchdog is unverified, so Katapult builds have the watchdog off and therefore cannot heat |

## Documents that disagree with the code

None known. The eleven disagreements found while writing these guides
(bean ksk-uzlr) were fixed in the documents (bean ksk-uf92).

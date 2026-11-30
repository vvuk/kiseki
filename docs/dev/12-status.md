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
| step rate at the limit | not run; four motors at the limit fail on the bench image (ksk-afus) | 69 to 73 |
| TMC2209 over UART | not run | 27 to 30, 35, 37 |
| inputs, endstops, homing, relayed stops | not run | 23 to 25, 32 to 34, 39 |
| host-loss release, signals, watchdog | not run | 40 to 46 |
| heaters, thermistors, fans | not run; default images cannot heat (no watchdog) | 51 to 61 |
| a print | not run | 62 to 68 |
| EBB36: boot, CAN link, discovery, Katapult over CAN | not run | 75 to 89 |
| eddy probe | not run | 90 to 105 |
| Octopus H723: everything | not run | 74, 106 to 131 |
| two-device printers, sensorless homing, Z tilt, bed mesh | not run | 132 to 147 |
| overrun guard, boot checks, lock-outs, logger flood on purpose-built test images | not run | 149, 154, 156, 157, 168 |

## Firmware images

Built while writing this guide, from `main`, with `arm-none-eabi-size`
(flash used = text + data):

| image | command | flash used | of |
|---|---|---|---|
| SKR Mini E3 V3.0, USB | `cargo build --release` | 147 096 B | 504 KiB (29 %) |
| SKR Mini E3 V3.0, probe on EXP1 | `KISEKI_PROBE=EXP1.4,EXP1.5 cargo build --release` | 147 088 B | 504 KiB |
| SKR Mini E3 V3.0, bench image | `cargo build --release --features bench-stream` | 152 872 B | 504 KiB |
| EBB36, CAN | `KISEKI_BOARD=btt-ebb36-v1.2 cargo build-small` | 102 988 B | 120 KiB (84 %) |
| EBB36, USB | `... KISEKI_LINK=usb cargo build-small` | 101 232 B | 120 KiB (82 %) |
| EBB36, CAN, eddy probe | `... KISEKI_PROBE=I2C.3,I2C.4 cargo build-small` | 115 360 B | 120 KiB (94 %; budget off) |
| Octopus V1.1 H723, USB | `KISEKI_BOARD=btt-octopus-v1.1-h723 cargo build-h7` | 136 572 B | 384 KiB (35 %) |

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
| thermal control and device-side safety | 7 | `docs/thermal.md` |
| print jobs, telemetry, monitor, web UI | 9 | `docs/monitor.md` |

## Design only

| subject | document |
|---|---|
| host daemon, object model, API, front ends beyond the monitor | `docs/host-architecture.md`, `docs/extensions-and-api.md` |
| Python extensions | `docs/extensions-and-api.md` |
| pressure advance, input shaping | `docs/motion-shaping-proposal.md` |
| CAN stop broadcast | `docs/triggered-stops.md` |
| housekeeping in its own interrupt (contexts step 4), dual-core | `docs/firmware-contexts-proposal.md` |
| config overlays, conditionals, macros | `docs/config.md` |

## In progress

* **Precisely timed step output** (bean ksk-3kkc). Design
  `docs/step-timing-proposal.md`; placement code, simulator back end and
  fw-core hooks are on `main` but unused by firmware images; the firmware
  mechanism is being built on a separate branch (chapter 6).

## Known open problems

Bugs and gaps with a bean, most relevant first. `beans list` has the full
set; there are about 150 open items, most of them planned work and not
defects.

| bean | problem |
|---|---|
| ksk-afus | bench profile `c` (four motors at 25 steps per tick) fails at once with `Late` on the SKR Mini: the tick costs more than its period. The advertised step limit is not reachable with four motors at once |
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

Found while writing these guides and deliberately not fixed here (the list
is also in bean ksk-uzlr):

| document | says | code |
|---|---|---|
| `fw/README.md` "Status" | segment queue depth 32 per motor | `motion::QUEUE_DEPTH` is 64 |
| `fw/README.md` "Status", "Flash with Katapult" | nothing has run on hardware; every Katapult command untested | the queue entries 148 to 167 and bean ksk-sta8 record SKR runs, including a Katapult flash |
| `fw/README.md` "Talk to the board" | identify example with `protocol_version: 11`, board hash `4ff523eacb76c37f`, nine capability fields | protocol version 12; the board file hashes to `2ae4bbb6a61d56e8` (device build hash `b969263cc63160f6` for USB); `Capabilities` has 13 fields |
| `fw/README.md` "Layout", "Status" | lists the source files without `logger.rs`, `ramtext.rs`, `sites.rs`, `socket_bus.rs`; calls the fault handlers "the crate's only `unsafe`"; 87 fw-support tests | those files exist; `unsafe` is also in the logger, the RAM copy and the priority setup; 158 tests |
| `docs/thermal.md` safety table | `HardFault` and `DefaultHandler` are "the crate's only `unsafe`" | as above |
| `README.md` | lookahead, heaters and extruders "not started"; `kiseki-cli stream` as a first thing to try | all implemented on the simulator; `stream` fails until `driver setup 0 --current A` has run |
| `docs/overview.md` | lookahead planner is design only; a rest-to-rest planner | the print-time queue with lookahead is implemented |
| `docs/motion.md` "Merging" | merge tolerance default 0 on USB | `MERGE_TOLERANCE_OTHER` is 0.1 (the doc comment on `QueueOptions::merge_tolerance` says 0 too) |
| `docs/host-architecture.md` "connect" | the reported hash must equal `Board::hash()` | the host compares with `Device::build_hash()` (board hash plus link name) |
| `docs/triggered-stops.md` status | the STM32 firmware side is not implemented | the firmware reads its inputs and runs fw-core's trigger code in the motion tick; it is untested on hardware (bean blt-omot in progress) |
| `docs/development.md` "Bootloader and flashing", "Hardware on hand" | reboot into the bootloader not implemented; two board files | `kiseki/bootloader/enter` and the 1200-baud rule are implemented; `boards/` has seven files |
| `docs/protocol.md` "Faults" | `FaultSource` and the fault codes listed without the thermal, probe and lock-out additions | `FaultSource::{Heater, Probe}` and 23 fault codes exist |

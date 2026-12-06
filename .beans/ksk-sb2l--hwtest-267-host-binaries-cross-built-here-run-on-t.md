---
# ksk-sb2l
title: 'hwtest 267: Host binaries cross-built here run on the Trident CM5 and see both boards'
status: completed
type: task
priority: normal
created_at: 2026-12-06T01:28:17Z
updated_at: 2026-12-06T02:09:41Z
parent: ksk-ucrl
---

Closes: the aarch64 cross-build and deploy work on the real Trident host.
Equipment: Trident, CM5 'bigfoot' (Debian 12, glibc 2.36), Octopus H723 on USB, EBB36 on can0 (USB-CAN adapter, 1 Mbit/s).
Setup: deploy from the dev box with the deploy script.
Do: on bigfoot run kiseki-printer --version, kiseki-device devices (USB) and kiseki-device devices --can can0; run one binary through the cargo runner.
Expected: every binary starts (no glibc symbol errors); the device listing works (boards running other firmware may show as not kiseki; nothing is flashed).

Implementation: ksk-90jo

## Result (2026-12-05): passed

Image/tree: main 14349656, deployed with `scripts/deploy.sh bigfoot configs/printers/trident-octopus-ebb36.kdl` to `~/kiseki/lpqpvxpm-14349656` (build 188 s, copy < 1 s). bigfoot: Linux 6.12.119 aarch64, glibc 2.36; binaries need GLIBC_2.35 at most. Nothing flashed, no output commands, no bring-up against the boards. Raw: `~/proj/kiseki-docs/bench-results/RESULTS-hwtest-267.md`.

- All five programs start on the CM5 (no loader/glibc error). None has a `--version` flag; each prints its usage instead.
- `kiseki-device devices` / `--usb-details`: `USB (/dev/serial/by-id): 0 device(s)`, rc 0. The Octopus runs other firmware and shows as `usb-Mainboard_stm32h723xx_31003E000651323235363233-if00`, which is not a Kiseki name.
- `kiseki-device devices --can can0`: `CAN can0 (passive scan): 0 device(s)`, rc 0, 10 ms, 2 frames sent. The EBB36 does not answer Kiseki discovery.
- `kiseki-device --serial <Octopus> identify`: `error: timeout waiting for kiseki/identify`, rc 1, 0.52 s. The board stays enumerated.
- `kiseki-printer --config configs/printers/trident-octopus-ebb36.kdl check`: rc 0, full summary.
- `--sim exec M17 G28 "G1 X100 Y100 Z10 F6000" M400 M114`: `X:100 Y:100 Z:10`, 27.7 s machine time in 0.9 s wall, rc 0.
- Cargo runner (`KISEKI_REMOTE_HOST=bigfoot cargo-zigbuild run ... -p kiseki-device -- devices --can can0`): built here in 34 s, ran on bigfoot with the same output, rc 0.
- can0: ERROR-ACTIVE throughout; bus-errors, arbitration-lost, error-warn, error-passive, bus-off, restarts and RX/TX errors all stayed 0. Open: can0 receives about 32 frames/s with no host program running (the EBB36's current firmware, presumably). IDs not seen because candump is not installed.
- No kiseki process was left on bigfoot.

## Summary of Changes

Ran on the Trident CM5. Cross-built host binaries, the deploy script and the cargo runner all work on glibc 2.36. Both foreign-firmware boards are handled cleanly: USB listing and CAN passive scan report 0 Kiseki devices, and identify times out with a clear error. The CAN error counters did not change.

## Correction (user, 2026-12-05)
The Trident's main board is a BTT Manta M8P V2.0 (STM32H723ZET6, CM5 on board), not an Octopus V1.1 H723: every "Octopus" above means that board. The config still names the Octopus board file until the Manta board file lands; the Octopus image must not be flashed onto it.

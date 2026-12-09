---
# ksk-nxdj
title: 'hwtest 346: Trident Manta image with M6..M8 unused (ksk-2056): bring-up passes, M6..M8 unavailable and ENABLE inactive, M1..M5 unchanged'
status: todo
type: task
priority: normal
created_at: 2026-12-09T05:42:50Z
updated_at: 2026-12-09T06:46:12Z
parent: ksk-ucrl
---

Closes: the claim of ksk-2056 that a config's image leaves every motor no stepper uses unused (inert: ENABLE held inactive, STEP/DIR untouched, reported unavailable) and that bring-up and motion on the used motors are unchanged. The Trident's Manta image is the first repo image to park motors; the unused-motor mechanism has not run on hardware before (hwtest 120, Octopus MOTOR7, is still todo).

Equipment: bigfoot (Voron Trident, Manta M8P V2.0 + EBB36); a multimeter.

Setup: `cargo build-fw configs/machines/bigfoot.kdl --device main --print` shows `unused-motors "M6,M7,M8"` and `socket-modules "M1=tmc2209,M2=tmc2209,M3=tmc2209,M4=tmc2209,M5=tmc2209"` (hash 0x80f00419b2a8e299 at ksk-2056); flash it (`--flash`).

Do:
1. `kiseki-device --usb <id> identify`: motors 5, 6 and 7 (M6, M7, M8) reported unavailable; M1..M5 available.
2. With the motor supply on, meter the ENABLE pins of M6, M7, M8 (PG11, PD6, PD2 per the board file): high (inactive, active-low), before and after bring-up.
3. `kiseki-printer --config configs/machines/bigfoot.kdl`: connect (no build-identity refusal, no unavailable-motor refusal), enable, home X Y Z, a few moves on every axis.
4. `kiseki-device --usb <id> motor 5 ...` (M6): refused as unavailable.
5. Optional: with nothing in sockets M6..M8, their comm pins (PG10, PD5, PC6) are inputs with the MCU pull-up from boot (since ksk-0dnm, driver-table slice 2: high, but a 10k to GND pulls them low).

Expected: as above; motion on M1..M5 as before the change (homing, moves, driver setup over the socket lines).

Implementation: ksk-2056

---
# ksk-2mu5
title: 'hwtest 357: Manta socket modules gated from boot (ksk-bg41): enable refused before setup and after a failed setup, flags kept over host loss'
status: todo
type: task
created_at: 2026-12-09T18:04:24Z
updated_at: 2026-12-09T18:04:24Z
parent: ksk-2l99
blocked_by:
    - ksk-nxdj
---

Closes: the claim of ksk-bg41 (driver table slice 3) on the Trident's Manta M8P V2.0: every socket module the printer config names is in the image's driver table and gated from boot, so no socket motor can be energised at the module's VREF/default current before bring-up configured it (before slice 3 a socket was ungated until kiseki/driver/attach); a module that fails setup stays gated; host loss releases every driver and keeps the configured flags (RAM). Blocked by hwtest 346 (the bigfoot Manta image with the derived socket-modules and unused M6..M8 comes up).

Equipment: the Trident (configs/machines/bigfoot.kdl), motor supply on, the gantry free to hold position; a multimeter on one socket's ENABLE (or watch the motor: an energised stepper holds, a released one turns by hand).

Setup: cargo build-fw configs/machines/bigfoot.kdl --device main --flash (a new image: SCHEMA_HASH changed in slice 3). Do not start kiseki-printer yet.

Do:

1. Fresh after reset, with kiseki-device on the Manta: driver info 0..4 (M1..M5, each TMC2209 at its config address, configured no); motor enable 0 (and each socket motor 0..4 the config uses): refused NotConfigured; the motor turns freely by hand; a socket the config does not use (5..7, M6..M8): driver info answers Unavailable.
2. Start kiseki-printer with bigfoot.kdl: bring-up passes; stop it (kill -9 to simulate a host loss) and wait 6 s: every motor released (turns by hand).
3. kiseki-device again (fresh session): driver info 1 shows configured yes (the flag survived host loss); start kiseki-printer again: bring-up passes (it sets every driver up again).
4. Power the Manta's motor supply off, reset the MCU, start kiseki-printer: bring-up fails naming the socket and the motor supply; kiseki-device motor enable <that motor>: refused NotConfigured.

Expected: as above; no socket motor energised in steps 1 and 4. Record: the refusals' text, anything energised unexpectedly.

Implementation: ksk-bg41

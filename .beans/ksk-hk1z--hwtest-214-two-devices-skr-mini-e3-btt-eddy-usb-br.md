---
# ksk-hk1z
title: "hwtest 214: Two devices: SKR Mini E3 + BTT Eddy USB bring-up"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-mchu
---

Hardware test 214 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 214" or "#214" mean this bean).

Implementation: none named by a bean id (see "Closes" below)
Related beans named in the text: ksk-5ocr, ksk-y5oo

- [ ] A printer config with `device "main"` (SKR) and `device "eddy"`
  (Eddy USB), the probe on `eddy:LDC`, Z homing by the probe: `machine`
  brings up both devices, both clock models settle, `eddy-probe` reads a height
  after calibration (`docs/eddy-probe.md`, "User procedure").

**Result 2026-12-02, second part (hardware session, Eddy USB on its own USB cable, not mounted, lying on the bench; SKR in the Ender 3 as `main`; `configs/printers/ender3-eddy-usb-hwtest.kdl`, branch eddy-usb-hw1):** both devices come up from one config (`machine configured`), `main` flashed with the config's image first; clock models after about 30 s: main -14.3 ppm, uncertainty 75 us; eddy +36.6 ppm, 191 us (at the first status: +69 ppm / 387 us and -298 ppm / 617 us). The probe is read through the session (#213). Not done: Z homing by the probe, calibration (the probe is not mounted).

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** both devices came up under the daemon from one config (`machine configured`), probe ids 0x5449 0x3055, free reading 3135.0 kHz +-9..14 Hz with the bed out of range. Calibration and Z homing by the probe done (96, 216). Clock models not read through the daemon; see ksk-y5oo.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.

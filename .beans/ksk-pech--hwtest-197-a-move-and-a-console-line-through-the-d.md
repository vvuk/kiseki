---
# ksk-pech
title: "hwtest 197: A move and a console line through the daemon (ksk-dbvq) (needs the user)"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-esyi
---

Hardware test 197 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 197" or "#197" mean this bean).

Implementation: ksk-dbvq

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- **Energised:** X and Y drivers enabled; X and Y home and move. No
  heater, no Z, no E.

- [ ] **Closes:** queued commands reach the real device through the
  daemon: enable, home, a move, `M114`.
- **Equipment:** as #196, the printer's bed clear, a hand on the power
  switch.
- **Do:** with the daemon of #196 up:

  ```sh
  $C enable
  $C home x y
  $C gcode G1 X50 Y50 F3000
  $C gcode M114
  $C status
  ```

- **Pass:** X and Y home as with `kiseki-cli --config ... machine home`;
  the toolhead moves to X50 Y50 and stops; `M114` and `status` say
  X 50.000 Y 50.000; nothing else moves; no fault.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** `enable`, `home x y`, `gcode "G1 ..."` (X/Y and Z moves) through the daemon moved as commanded.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.

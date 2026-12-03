---
# ksk-xdnq
title: "hwtest 239: Eddy calibration through the daemon on the Ender 3 (ksk-ffhm) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 239 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 239" or "#239" mean this bean).

Implementation: ksk-ffhm

- **Energised:** X, Y, Z motors (Z jogs blind), no heater.
- [ ] **Closes:** slice 1 of `docs/eddy-calibration-daemon-proposal.md` on
  hardware: the daemon holds the session; a new calibration is in force
  without a restart.
- **Prerequisites:** `configs/printers/ender3-eddy-hwtest.kdl` does not
  load until its PLACEHOLDERs are measured and filled in: run tests 195
  and 190 to 194 first (in their order), which fill in the Z facts (Z
  rotation distance, direction, travel, the probe's offsets and its
  calibration position).
- **Do:** `kiseki-daemon --config configs/printers/ender3-eddy-hwtest.kdl`;
  then `kiseki-cli --daemon enable`, `home x y`, `eddy start`, `eddy jog 1`
  (watch: the nozzle must go UP; if not, `estop`), lower with `eddy jog
  -1`, `-0.1`, `-0.02` onto paper, `eddy accept`, then `kiseki-cli --daemon
  home z` and `reload`. Once, before accept: `eddy reset-jog nozzle-clear`
  only with the nozzle visibly clear (it prints the budget it read and
  resets exactly that).
- **Expected:** every jog moves once; accept writes the file and reports
  RMS; `home z` succeeds at once; `reload` answers unchanged and keeps
  homing.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** start, jog, accept and `home z` through the daemon as described; the new calibration was in force without a restart (`home z` right after accept). Not done: `reload` answering unchanged after it.

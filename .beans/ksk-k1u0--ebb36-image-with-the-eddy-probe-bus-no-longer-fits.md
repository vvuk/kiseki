---
# ksk-k1u0
title: EBB36 image with the eddy probe bus no longer fits the Katapult region
status: todo
type: task
created_at: 2026-12-03T01:19:37Z
updated_at: 2026-12-03T01:19:37Z
---

After ksk-i5di (run-time I2C bus mode) the EBB36 image with KISEKI_EDDY_PROBE=I2C.3,I2C.4 measures text 122668 + data 272 = 122940 bytes (main before: 121884), 60 bytes over the 120 KiB Katapult FLASH region; the link fails (AGENTS.md fw block line KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_EDDY_PROBE=I2C.3,I2C.4 cargo build-small). The user said to ignore the EBB36 budget for now (2026-12-02). Likely cost: embassy-stm32's I2C timing computed at run time for two clocks instead of one constant. Options: precompute both timings, trim elsewhere, or drop the probe bus from the EBB36 small image.

- [ ] measure where the 1 KiB went (cargo bloat / nm --size-sort)
- [ ] bring the EBB36 probe image back inside the budget, or decide with the user

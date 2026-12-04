---
# ksk-ayz4
title: "hwtest 007: Clock sync: rate and residual"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 7 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 7" or "#7" mean this bean).

Implementation: blt-wqu8
Open issue: ksk-l02j (the recorded result failed part of this test).

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** five default `clock` runs: -41.39, -0.48, -5.75, -0.55, -16.04 ppm, max residual 7070, 679, 1918, 1569, 6845 ticks: |ppm| < 100 passes, but the runs do not agree within a few ppm and the residuals exceed "a few hundred" (FAILED as written). `clock --seconds 5` x3: -15.14, +10.24, -4.96 ppm, residual 374/226/245 ticks. Bean ksk-l02j.

- [ ] **Closes:** blt-wqu8 ("Results in design doc").
- **Do:** `$DEVICE --serial $DEV clock`, five times.
- **Expected:** `rate 8000xxx.x Hz (+N.NN ppm)` with |ppm| below ~100 (the
  8 MHz crystal's tolerance), the five values agreeing within a few ppm;
  max residual a few hundred ticks or less. Record all five lines in blt-wqu8.

---
# ksk-l02j
title: 'Clock exchange on USB: short runs spread tens of ppm, residuals up to ~7000 ticks'
status: todo
type: bug
created_at: 2026-12-01T06:09:54Z
updated_at: 2026-12-02T12:00:00Z
---

Hardware session 2026-11-30 (SKR over USB, idle): five default `kiseki-device clock` runs gave -41.39, -0.48, -5.75, -0.55, -16.04 ppm with max residual 7070/679/1918/1569/6845 device ticks (hardware test #7 expects agreement within a few ppm and residuals of a few hundred). `clock --seconds 5` gave -15/+10/-5 ppm, residuals 226-374. Machine bring-up's first status: -145.1 ppm, uncertainty 290.9 us (#36 expects +-100 ppm, < 250 us); the background service settled it to about -15 ppm / 84 us. Find whether it is host-side USB latency outliers (filtering) or the sampling; decide whether the #7/#36 expectations or the estimator change.

- [ ] Measure the per-sample round trips and find the outliers
- [ ] Fix the estimator or the expectations in #7/#36

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 007 (ksk-ayz4, todo)
- hwtest 036 (ksk-hbzd, completed)

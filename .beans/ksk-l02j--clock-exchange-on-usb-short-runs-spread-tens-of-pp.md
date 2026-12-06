---
# ksk-l02j
title: 'Clock exchange on USB: short runs spread tens of ppm, residuals up to ~7000 ticks'
status: todo
type: bug
priority: normal
created_at: 2026-12-01T06:09:54Z
updated_at: 2026-12-06T18:59:37Z
---

Hardware session 2026-11-30 (SKR over USB, idle): five default `kiseki-device clock` runs gave -41.39, -0.48, -5.75, -0.55, -16.04 ppm with max residual 7070/679/1918/1569/6845 device ticks (hardware test #7 expects agreement within a few ppm and residuals of a few hundred). `clock --seconds 5` gave -15/+10/-5 ppm, residuals 226-374. Machine bring-up's first status: -145.1 ppm, uncertainty 290.9 us (#36 expects +-100 ppm, < 250 us); the background service settled it to about -15 ppm / 84 us. Find whether it is host-side USB latency outliers (filtering) or the sampling; decide whether the #7/#36 expectations or the estimator change.

- [ ] Measure the per-sample round trips and find the outliers
- [ ] Fix the estimator or the expectations in #7/#36

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 007 (ksk-ayz4, todo)
- hwtest 036 (ksk-hbzd, completed)


## Note 2026-12-06 (ksk-23tv)

Probably the same mechanism as ksk-23tv: `kiseki-device clock` sampled at a fixed 5 ms, which locks the request to one phase of the USB poll frame (on the Trident a fixed period gave either a narrow fast or a narrow slow round trip; RESULTS-ksk-23tv.md), and its max residual is over all samples. ksk-23tv dithers every clock sample by 0 to 1 ms (the `clock` command too, which now also prints the model's uncertainty) and fits only the lowest-RTT samples with a measured spread term. Not closed: nothing was re-measured on the SKR, the per-sample round trips there are still unrecorded, and a 50-sample, 250 ms run cannot pin the rate to a few ppm whatever the estimator (8 fast samples over 250 ms). Hwtest 7's expectations (agreement within a few ppm, residuals of a few hundred ticks over all samples) need revisiting against the dithered tool: residuals over all samples now include the slow-phase ones by design.

When re-measuring, log the host's time-sync state (frequency, recent changes): since the ksk-23tv fix round the model adds a 3 ppm rate-wander term and restarts its fit after a rate step, so host frequency updates now show in the figure.

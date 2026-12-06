---
# ksk-0b03
title: CLOCK_MONOTONIC_RAW as the host time base of clock models
status: todo
type: task
priority: low
created_at: 2026-12-06T20:40:59Z
updated_at: 2026-12-06T20:40:59Z
---

chrony slews CLOCK_MONOTONIC at up to 83 333 ppm after boot or a network hiccup; the clock model's rate-step cover ends near 20 ppm (steps of 50 ppm and more are understated for their first second; at 200 ppm 4.1x, 15 gate misses in 22 530 checks at 350 us). Take the model's host time from CLOCK_MONOTONIC_RAW (never slewed), which removes NTP rate steps as a class. A kiseki-time design question. Found in the ksk-23tv delta review.

---
# ksk-acws
title: "hwtest 058: ADC sampling does not disturb the motion tick"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 58 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 58" or "#58" mean this bean).

Implementation: ksk-ps5w

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** ksk-ps5w (timing).
- **Do:** with both heaters holding temperature, run the square program
  (`kiseki-cli --config configs/printers/ender3-skr-mini.kdl gcode configs/printers/square.gcode`)
  and read the RTT log line `motion tick max cost`.
- **Expected:** the max cost stays below the 400-tick period and within
  about 10 % of the value without heaters (the thermal work in the
  interrupt is a few comparisons per tick plus 2 ADC loads every 15.6 ms).

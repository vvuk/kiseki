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

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** ksk-ps5w (timing).
- **Do:** with the daemon `kiseki-printer --config
  configs/printers/ender3-skr-mini-test-fixture.kdl` running and both heaters holding
  temperature (`kiseki-cli gcode 'M140 S60'`, `kiseki-cli gcode 'M104
  S200'`, wait for them), run the square program (`kiseki-cli enable`,
  `kiseki-cli batch configs/printers/square.gcode --stats`) and read the
  RTT log line `motion tick max cost`.
- **Expected:** the max cost stays below the 400-tick period and within
  about 10 % of the value without heaters (the thermal work in the
  interrupt is a few comparisons per tick plus 2 ADC loads every 15.6 ms).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.

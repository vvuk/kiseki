---
# ksk-i56r
title: "hwtest 051: ADC reads a known resistor and room temperature"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 51 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 51" or "#51" mean this bean).

Implementation: ksk-ps5w

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main` for `ender3-skr-mini-eddy.kdl`, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` for `ender3-skr-mini-test-fixture.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** thermistors only (both EPCOS B57560G104F, configured as `temperature-sensor`, no heater): hotend 21.3 °C, bed 21.6 °C; 60 s at 1 Hz: hotend 21.0..21.6 (mean 21.31), bed 21.3..21.7 (mean 21.48); the user's room thermometer agrees. Noise +-0.3 °C: met. Known-resistor part not done.

- [ ] **Closes:** ksk-ps5w (ADC path).
- **Needs:** firmware with this branch flashed (with the IWDG: `--config-node 'firmware { watchdog #true }'` for Katapult builds, else heating is refused), 24 V off (USB power is
  enough), thermistors unplugged, a 10 kΩ and a 100 kΩ 1 % resistor.
- **Do:** plug the 100 kΩ resistor into TH0 and the 10 kΩ into THB, start
  the daemon `kiseki-printer --config ...` and run `kiseki-cli temps` from
  a second terminal; stop the daemon (Ctrl-C); then plug both thermistors
  back and do the same again after the printer has stood at room
  temperature for an hour (room thermometer next to it).
- **Expected:** 100 kΩ reads 25 °C ± 1 on an `ntc-100k-3950` /
  `epcos-b57560g104f` heater (R25 = 100 kΩ); 10 kΩ reads 87.7 °C on the
  3950 beta curve (85.4 °C on the EPCOS table) ± 1 (resistor tolerance);
  with the thermistors, both read
  room temperature ± 3 °C. Note the RTT log line listing the ADC channels
  (`ADC ["TH0", "THB"]`). Readings steady to ± 0.3 °C at room
  temperature (noise).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.

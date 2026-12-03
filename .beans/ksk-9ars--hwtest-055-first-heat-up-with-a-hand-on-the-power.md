---
# ksk-9ars
title: "hwtest 055: First heat-up with a hand on the power switch"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 55 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 55" or "#55" mean this bean).

Implementation: ksk-ps5w

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-12-02 (hardware session, SKR in the Ender 3, main 179354fd, `configs/printers/ender3-heat-hwtest.kdl` with the watchdog on, build hash 0x4d890e3285aaca69):** no fault. Hotend to 200 °C: about 100 s from a start near 40 °C (10 s samples: 52.5, 80.5, 105.7, 128.5, 149.6, 169.0, 187.5, 197.5 °C; a dip to 196.9 °C at full power was the user's contact thermometer touching the block); 5 min hold on bang-bang (hysteresis 2), 20 s samples: 196.5..201.1 °C (0.5 °C below the expected +-3 on the cold side); the heat-break fan (FAN0) forced on by the device above 50 °C, running (user); off at target 0. The contact thermometer's reading was not recorded. Bed to 60 °C: 27.9 -> 61.4 °C in 2 min 15 s; about 2.5 min hold (hysteresis 1), 15 s samples: 59.0..61.4 °C; off at target 0.

- [ ] **Closes:** ksk-ps5w (first heat).
- **Needs:** 51-54.
- **Do:** `$M "heat hotend 200; wait hotend; temps; sleep 60; temps; heat hotend 0"`
  watching the temperature with an independent thermometer (thermocouple
  on the block) if available; then the bed to 60 °C the same way.
- **Expected:** the hotend reaches 200 °C in about 1.5-3 min (stock 40 W
  cartridge), holds within ± 3 °C on bang-bang (± 2 °C hysteresis plus
  overshoot), the independent thermometer agrees within ± 5 °C (the
  3950 beta model is approximate at 200 °C); the heat-sink fan comes on
  above 50 °C. Bed: 60 °C in a few minutes. Any reading that does not
  rise within the first 20 s at full power: the host faults ("not
  heating"); switch off and check the wiring.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.

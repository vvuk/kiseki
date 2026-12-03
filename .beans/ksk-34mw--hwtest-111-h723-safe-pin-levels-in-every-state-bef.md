---
# ksk-34mw
title: "hwtest 111: H723: safe pin levels in every state, before connecting anything"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 111 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 111" or "#111" mean this bean).

Implementation: ksk-rm47 (named in the queue section "Octopus V1.1 H723 first power-up (106-115)"; the test itself names no bean)

- [ ] **Closes:** safe-pins-first on the H7 (every heater, fan, driver
  ENABLE and STEP driven inactive before clock init), the 8 motors' pins,
  the outputs while the image refuses to run or resets in a loop.
- **Equipment:** multimeter, 24 V on the main and bed inputs, NO heaters,
  fans or driver modules connected.
- **Do:** measure each heater output (BED-OUT, HE0..HE3) and fan output
  (FAN0..FAN5) against its supply, and every socket's EN (3.3 V =
  disabled) and STEP (0 V) pin: at power-on, during Katapult's wait,
  after Kiseki boots, after `kiseki-device bootloader`, after a reset; while
  the wrong-crystal image of test 108 runs (refusing, LED fast); while
  that image is built with `--config-node 'firmware { watchdog #true }'` (refuse, IWDG reset,
  refuse: a reset loop); and while the `watchdog-test` image of test 110
  is hung and resetting.
- **Expected:** every heater and fan output off in every phase (HE3,
  FAN4 and FAN5 too); every EN at 3.3 V, every STEP at 0 V, MOTOR3 EN
  (PA0) included. No glitch visible on a meter during the reset loop
  (the board's pull-downs hold the gates across each reset; a scope on
  BED-OUT's gate, if available, shows no pulse).

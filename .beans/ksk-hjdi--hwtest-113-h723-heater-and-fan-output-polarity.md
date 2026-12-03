---
# ksk-hjdi
title: "hwtest 113: H723: heater and fan output polarity"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
blocked_by:
    - ksk-wbzh
    - ksk-34mw
---

Hardware test 113 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 113" or "#113" mean this bean).

Implementation: ksk-rm47 (named in the queue section "Octopus V1.1 H723 first power-up (106-115)"; the test itself names no bean)

- [ ] **Closes:** the active-high heater and fan gates on the H723 build
  (board file, test 74 Expected).
- **Requires:** tests 110 (a) and 111 passed.
- **Do:** with a `--config-node 'firmware { watchdog #true }'` image (test 110 established it;
  only if 110 (c) showed the IWDG survives into Katapult, use
  `--config-node 'heat-without-watchdog #true'` instead, operator present), connect a
  12 V lamp or a resistor load (not a heater) to each of BED-OUT,
  HE0..HE2 and a fan to FAN0..FAN3 in turn; configure the heater with a
  short command (and the printer config flag the image needs) and the fan
  with a duty; then stop. Then, with a lamp-load heater on under a
  thermistor channel (a 100 kΩ resistor in place of the thermistor),
  unplug that resistor.
- **Expected:** each output switches on when commanded and off at the
  deadline, on `halt`, on USB unplug and on reboot into Katapult. The
  unplugged resistor (open input, out of range) turns the lamp-load
  heater off with a sensor fault (the nearest end-to-end check of the H7
  ADC path; ADC3 out of service cannot be injected).

---
# ksk-p2n0
title: "hwtest 115: H723: inputs"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 115 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 115" or "#115" mean this bean).

Implementation: ksk-rm47 (named in the queue section "Octopus V1.1 H723 first power-up (106-115)"; the test itself names no bean)

- [ ] **Closes:** the input table on the H7 (DIAG0..DIAG7, PWR-DET,
  SENSOR, header pins).
- **Do:** configure DIAG0..DIAG7, PWR-DET and SENSOR as inputs
  (`kiseki/input/cfg`), toggle each with a switch to GND (DIAG*,
  PWR-DET) or the probe port signal (SENSOR, optocoupler), read them.
- **Expected:** each reads the switch state with the board's pull-ups;
  SENSOR high while the probe output sources current; no other input
  changes.

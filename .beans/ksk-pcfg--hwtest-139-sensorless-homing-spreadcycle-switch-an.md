---
# ksk-pcfg
title: "hwtest 139: Sensorless homing: SpreadCycle switch and restore keep the position"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-2l99
---

Hardware test 139 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 139" or "#139" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] **Closes:** the PROPOSED claim that releasing only the DIAG motor for
  the StealthChop switch (and back) does not move the head (the driver keeps
  its microstep counter; the rotor returns at enable).
- **Equipment:** the Trident (A/B `driver-mode "spreadcycle"`), a dial
  indicator on the X carriage.
- **Do:** home X and Y; jog to X 150 Y 150; note the indicator; `home y`
  (which releases B twice) and jog back to X 150 Y 150; repeat five times;
  then `driver status` on MOTOR0/1 (stealth flag clear = SpreadCycle).
- **Expected:** X reading unchanged within 0.02 mm after each Y homing;
  drivers back in SpreadCycle. A shift means the homed state of the other
  axis must be cleared after a switch (report it; bean).

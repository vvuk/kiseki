---
# ksk-n3a7
title: "hwtest 071: Step evenness and motor noise at high rates"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 71 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 71" or "#71" mean this bean).

Implementation: ksk-puy1 (named in the queue section "Step rate (69-73)"; the test itself names no bean)

- [ ] **Closes:** whether the clumped steps (25 in about 30 us, then a
  gap, every 50 us) are acceptable for noise and torque.
- **Equipment:** a motor on X, 12/24 V, ears; optionally a microphone.
- **Do:** run X at 100, 250 and 500 k steps/s (e.g. 1/64 or 1/256
  microsteps to reach them at safe speeds), StealthChop and SpreadCycle.
- **Also:** the TMC2209 datasheet maximum step frequency (about 6 MHz) is
  not approached (bursts at about 0.8..1.3 MHz); what is unverified is
  MicroPlyer and the motor with 25 steps bunched in 30 us then a pause.
- **Expected:** record noise and any lost steps (home again: within one
  full step). If clumping is audible or costs torque, raise the priority of
  the even-spacing beans (second interrupt or timer/DMA pulse trains).

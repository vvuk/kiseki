---
# ksk-vipw
title: "hwtest 067: Pause, resume and cancel on hardware"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
blocked_by:
    - ksk-pkmu
---

Hardware test 67 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 67" or "#67" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] **Closes:** job pause/resume/cancel on hardware.
- **Needs:** #66.
- **Do:** during a print press `p`; wait 30 s; `r`. Second print: `c`
  mid-layer. Third: `p` during the M109 wait, then `r`.
- **Expected:** pause stops at rest within about 3 s (2 s planned ahead
  + horizon + pending + the move under way; `p` then `c` before it is at
  rest cancels at once; `p` then `r` before it is at rest keeps printing), no lost steps (the
  resumed layer lines up with the one before), heaters hold their targets
  while paused; resume continues seamlessly; cancel stops within a fraction
  of a second without a jolt, heaters and fan off, machine Ready and
  homed, motors enabled; pause in M109 keeps heating, resume completes the
  wait.

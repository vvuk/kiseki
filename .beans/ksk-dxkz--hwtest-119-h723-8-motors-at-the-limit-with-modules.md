---
# ksk-dxkz
title: "hwtest 119: H723: 8 motors at the limit with modules"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 119 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 119" or "#119" mean this bean).

Implementation: ksk-kv0j, ksk-4jsr (named in the queue section "Octopus V1.1 H723 step output (116-121)"; the test itself names no bean)

- [ ] **Closes:** socket motors end to end without a driver bus (not
  gated, enable and stream start accepted), DIR/STEP on 4 ports with real
  drivers.
- **Do:** TMC2209 modules in step/dir mode, current set low on the
  potentiometer, motors unloaded; run all 8 at 16 steps per tick (at 16
  microsteps about 106 rev/s is too fast for a real motor: use the
  printer limit the planner gives, then one motor at the limit unloaded
  at 256 microsteps); reverse.
- **Expected:** every motor turns the commanded distance (mark and
  compare); no lost steps at reversal.

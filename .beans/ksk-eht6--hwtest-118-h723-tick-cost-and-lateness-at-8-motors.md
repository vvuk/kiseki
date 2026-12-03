---
# ksk-eht6
title: "hwtest 118: H723: tick cost and lateness at 8 motors x 16"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 118 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 118" or "#118" mean this bean).

Implementation: ksk-kv0j, ksk-4jsr (named in the queue section "Octopus V1.1 H723 step output (116-121)"; the test itself names no bean)

- [ ] **Closes:** the H7 column of the whole-interrupt budget
  (`docs/motion.md`), the 16-step limit (upper-end estimates, with the
  settle DSB).
- **Do:** as 117, 8 motors at 16 steps per tick for 10 s, read the boot
  log's tick cost line (`tick_cost_max`, lateness, overruns) and toggle a
  spare pin around the interrupt on the scope.
- **Expected:** worst motion-interrupt time <= 40 us (320 device ticks);
  no `Late` fault; lateness within a few us; 8 streams at that rate over
  USB FS keep credit (no underrun, no `QueueFull`: the simulator test uses
  a virtual link, not a USB-FS bandwidth model). If more, lower
  `H7_SLOT_COST` (kiseki_fw_support::step) to match the measured slot and
  rebuild; if far less, record the measured slot and consider raising
  (rule: the worst-case estimate, or the measured worst case, must fit
  the slot budget).

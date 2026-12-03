---
# ksk-tqoy
title: Measure motion tick cost, then consider a faster motion tick or a larger MAX_STEPS_PER_TICK
status: completed
type: task
priority: normal
created_at: 2026-11-27T20:49:17Z
updated_at: 2026-12-03T07:08:03Z
---

Deferred from ksk-puy1. MAX_STEPS_PER_TICK=25 rests on a cycle-count estimate (slot ~1.2 us, ~31 us worst burst of the 50 us tick). After hardware tests #69, #70 and #73 give the real slot length and tick cost, raise the limit if headroom allows (D1_LIMIT 128 is the evaluator's bound) or raise the tick rate for shorter clumps; a single-deadline wait (no counter read after each write) would shorten the slot.


## Summary of Changes
Closed in the stale-bean review 2026-12-02 (user approved): the work is done; remaining items are hardware tests (hwtest beans) or split elsewhere (ksk-e8bj's vcan test -> ksk-wfxv; ksk-dxqj sensor-only -> ksk-2qdz; ksk-qec4 slice 5 -> ksk-64cy; ksk-z4ke done by ksk-aqh1).

---
# ksk-jt2j
title: Straight run slows near its start, shaper or not (lookahead start-up commits too early)
status: todo
type: bug
created_at: 2026-12-04T05:35:15Z
updated_at: 2026-12-04T05:35:15Z
---

Seen while testing ksk-9ubx; reproduced on main (0083115d) by its review. The Ender test fixture, homed, travel to (20,100), then 20 collinear printing moves along X to 220 at 80 mm/s queued in a tight loop: the toolhead slows hard near x = 20 (the end of the second move). With input-shaper mzv 40 Hz on X: 3.6 mm/s there. With no shaper, same conditions: 21.6 mm/s at the same place (coarse sampling; the true minimum is probably lower). So it is not caused by the shaper; the shaper only deepens it.

Likely diagnosis (not yet confirmed in code): the queue commits the run's first window as soon as the first moves arrive, before the third move is queued; lookahead plans the known tail to rest, and a later move cannot raise a junction already committed. The shaper's longer committed horizon holds more of that tail. This is lookahead start-up starvation (a start delay or a minimum lookahead before the first commit), not a shaper bug.

Reproduce: crates/kiseki-machine/tests/advance_live.rs, `straight()` with 20 moves at 80 mm/s, measure `min_speed(20, 200)` with and without a shaper (advance_turned_on_inside_a_shaped_run measures only from x = 60 because of this). The fix's test should check the speed through the whole run.

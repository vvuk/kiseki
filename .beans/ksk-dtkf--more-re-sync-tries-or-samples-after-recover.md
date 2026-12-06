---
# ksk-dtkf
title: More re-sync tries or samples after recover
status: todo
type: task
priority: normal
created_at: 2026-12-06T20:40:59Z
updated_at: 2026-12-06T20:40:59Z
---

After recover (8 samples 50 ms apart) the first move's ensure_clock (3 x 8 samples) runs out of re-syncs about 10 % of the time on a 1 ms frame link and 46 % on wide symmetric 0-500 us jitter; queue.rs start_run turns the refusal into Lost (a fault). Fix: recover takes 16 to 24 samples, or ensure_clock gets more tries while the figure falls; test recover then G1 at once on a frame_up = 1 ms sim; document what happens when it still fails. Found in the ksk-23tv delta review (rv_delta.rs rvd_after_recover).

---
# ksk-6q8k
title: "hwtest 170: Timed step output, fix round B: advertised limit, entries, run cap, guard (ksk-3kkc; slot table superseded by #171)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 170 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 170" or "#170" mean this bean).

Implementation: ksk-3kkc

- [ ] **Closes:** the fix round's estimates (`docs/decisions.md` rows
  "Timed G0 limit", "event interrupt runs", "overrun guard"): the event
  interrupt's cost model `step_play::G0_COST` (36 device ticks per entry
  with one pulse, 24 per further pulse), the advertised 4 steps/tick
  (40 k steps/s per motor), handler entries following events (an idle
  stream about one entry per 4 frames), the longest run, and the guard
  judging SysTick's own work.
- **Equipment:** as #169 (SKR Mini E3 V3.0 over USB, VM off; analyser
  only for the mirror images).
- **Build:** the four ELFs and the host of the fix round's handoff
  (`fw/target/steptime-b/`: `skr-bench-timed.elf` without mirror pins,
  `skr-bench-timed-mirror.elf`, `skr-bench-burst-mirror.elf`,
  `skr-normal.elf`).
- **Do:** flash `skr-bench-timed.elf`; boot log `max 4 steps/tick =
  40000 steps/s per motor`; `kiseki-device --serial DEV bench stream
  --profile all`, save the report. Then the mirror images with the
  analyser as #169.
- **Expected (estimates):**
  * every profile, profile c (four motors at the new limit, reversing)
    included: steps lost 0, no `InternalError`, no guard trip, final
    positions bit-exact; profile c shows steps to the tail (budget) > 0.
  * handler entries (`runs` per window, kiseki-cli timing) about the
    events plus one kick per frame with work, not two per frame; idle
    ticks: about one entry per 4 frames.
  * handler run max <= about 5 us (40 device ticks) in profiles a, b and
    d; its path line names what the longest run did; <= about 10 us in c.
  * tick typical on a no-step tick within about 20 device ticks of the
    burst build's (no kick entry per tick any more).
  * "begun after their start": 0 or 1 (frame 0) per window.
  Record the per-entry and per-pulse cost (run max of an isolated event;
  run max / pulses of a capped run) and re-derive `G0_COST` /
  `G0_TIMED` from them.

---
# ksk-ydiy
title: "hwtest 069: Step slot timing at the limit, one motor"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 69 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 69" or "#69" mean this bean).

Implementation: ksk-puy1 (named in the queue section "Step rate (69-73)"; the test itself names no bean)

- [ ] **Closes:** slot length and pulse widths of the parallel step slots.
- **Equipment:** logic analyser on X STEP PB13 and X DIR PB12 (>= 24 MS/s;
  50 MS/s or more is better for the widths). No motor needed (VM on for
  `driver setup`).
- **Do:** on the sweep bench image of #73 (`--set burst-limit=25`,
  drivers held off: the analyser sees the STEP and DIR pins all the same),
  `$DEVICE --serial $DEV bench stream --profile c --steps 25 --seconds 2`
  (motors 0-3 at 25 steps per tick, reversing every 400 ticks; it may end
  in `Late`, which does not matter here), capturing X STEP and DIR (a
  plain bench image, limit 25, streams the same; the sweep image just
  carries its own build hash).
- **Expected:** 25 pulses per burst (one burst per 50 us tick until a
  fault); STEP high >= 250 ns (analyser on 2026-11-30: 417-542 ns), low
  >= 250 ns, slot about 1.1 us (record it: it is `G0_BURST_COST.slot`, 8
  device ticks per us, cross-check with #73's refit); DIR changes >= 250 ns
  before the first STEP edge after a reversal and >= 250 ns after the
  last edge before it.

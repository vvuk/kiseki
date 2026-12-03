---
# ksk-nx6m
title: "hwtest 172: Timed step output, review C round: one entry per step, path-independent step time (ksk-3kkc)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 172 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 172" or "#172" mean this bean).

Implementation: ksk-3kkc

Images in `fw/target/steptime-b/` (commands in the bean's round-C summary):
`skr-bench-timed.elf` (full statistics), `skr-bench-timed-lean.elf`
(busy/entries/steps only: the true handler cost),
`skr-bench-timed-mirror.elf`, `skr-bench-burst-mirror.elf`, `skr-normal.elf`.

1. Lean image, profile a (one motor, 1000 steps/s) and the four-motor print
   mix: `handler entries` equal to `steps` (one per step, was 2); busy per
   step (expected 70-90 device ticks); set `G0_COST.entry` from it.
2. Full image, same profiles: step lateness histogram. Expected nearly all
   steps <= 0.25 us; a tail up to the longest PRIMASK section. If steps
   sit at a fixed lateness above 0.25 us, raise `PlayTiming::lead` /
   `lead_kick` by that much.
3. Mirror image on the analyser, profile a: STEP intervals within +-125-250
   ns of 1000 us except where a critical section delayed an entry (the
   +-4.5 us cluster of round C gone).
4. Profile c (four motors starting and reversing together at the limit):
   completes without `Late`; the overrun monitor now judges the tick's own
   cost (wall less TIM2 busy).
5. Profile b on burst and timed: same steps in the same time (bench
   recording at the device's tick rate is still OPEN, see the handoff).

**Results 2026-11-30 (SKR, no motor driven):**

- [x] 1. Lean timed image, one motor: 30 422 steps in 30 422 handler
  entries (one per step); handler 78.7 device ticks per step (about 630
  cycles); tick typical 157 of 800; 0 overruns. `G0_COST.entry` set to 79
  (landing round). Four-motor print mix: 0 overruns, tick max 641,
  bit-exact.
- [x] 4. Limit profile (4 motors x 1 step/tick): completes bit-exact; tick
  typical 677 of 800, 761 overrunning ticks (monitor counts, no fault);
  handler 50 device ticks per step (coincident steps share entries).
- [x] 3. Analyser, mirror image, one motor at 1000 steps/s: 80 % of
  intervals within 0.25 us, 88 % within 1 us; clusters at +-2.7, +-3.3,
  +-4.3 us, extremes +-4.4 us. The clusters match interrupt-masked
  sections longer than the 1 us lead (Embassy's time queue and USB; our
  outbox copy): open (landing review finding 4), recorded as known jitter
  of the experimental option.
- [!] The mirror bench image tripped the overrun guard (window rule) on
  the limit profile: expected at the advertised limit (about 3 % margin
  on the 7/8 window; the mirror writes add to it). The model's tick at the
  limit (666) is asserted within the window budget at compile time; the
  measured one is not. Not a hazard (tripping is the safe direction).
- [ ] 2, 5 and the catch-up counter (timing page 2 `catch_up`, `kiseki-device
  bench stream`): not yet run. Expected `catch_up` 0 on every profile.

---
# ksk-7abj
title: "hwtest 164: Four motors over USB: no reply lost, profile b runs (ksk-t9n3)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 164 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 164" or "#164" mean this bean).

Implementation: ksk-t9n3

- [ ] **Closes:** the transmit fix of ksk-t9n3 (`docs/protocol.md`
  "Transmit queue and reply matching").
- **Equipment:** SKR Mini E3 V3.0 (USB), the bench image of the fix
  (same safety precondition as #163).
- **Build / do:** the `bench-stream` ELF of the ksk-t9n3 handoff and the
  `kiseki-cli` of the same commit:
  ```sh
  $DEVICE --serial $DEV bench stream --profile a --seconds 30
  $DEVICE --serial $DEV bench stream --profile b --seconds 60
  $DEVICE --serial $DEV bench stream --profile c --seconds 30
  ```
- **Expected:** every profile ends `fault: none; final positions
  bit-exact`; `enqueue replies lost (host count): 0` in every report;
  `tx dropped` may be nonzero (topics only: thermal reports refused
  while the queue is near full) but profile b no longer fails. Before the
  fix: b failed within seconds with motor 0 `SequenceGap` 77/78.
  Results 2026-11-29 on `e52ca555` (raw logs kept outside the repo):
  a, b and d done. Profile b (four motors) runs 60 s bit-exact with 0
  replies lost, from SRAM (tick typical 176, max 730 device ticks; 1 338
  overrunning ticks of 1.17 M) and from flash (typical 214, max 868;
  3 463 overruns); one motor 99 (SRAM) vs 123 (flash). Worst entry
  lateness about 1 550 at the USB handle site (lock hold max about
  1 600; work before the lock max 7 225-8 321): contexts step 3's job
  (ksk-dhie), not this fix. **Profile c fails** at once on both images
  with `System/Late` (detail 4 236 SRAM / 6 172 flash, zero samples):
  the overrun monitor (cost over the period for several ticks in a row
  while moving), not a late start (diagnosis in bean ksk-t9n3: tick
  cost at 4 motors x 25 steps). Still owed: c, and a re-run of b on the
  fix round's image (session-bounded wait; minor fixes).
  Profile c on the burst build (ksk-afus, diagnosis 2026-11-30): rerun
  `bench stream --profile c` on the burst bench image together with a
  tick-profile run; expected `System/Late` again, because 4 motors x 25
  steps/tick is over the tick budget on the G0 (slot loop about 29 us of
  50 us plus evaluation; profile b alone already peaks at 730 of 400
  ticks), which is the #73 pass criterion failing, not a host or profile
  fault. The bench profile and host stream start are exercised bit-exact
  at 25 steps/tick on the simulator. Decision owed (user-visible): lower
  the burst `MAX_STEPS_PER_TICK` of the SKR until #73 passes.
  User decision 2026-11-30: set from the cost model now; after the delta
  review the limit was held at 25 (the model is unvalidated: decisions
  "Burst G0 limit: OPEN pending #73"). The profile c rerun at a lower count
  and the sweep are in #73 (`profile c --steps N`).

---
# ksk-8715
title: "hwtest 070: Four motors stepping in parallel slots"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 70 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 70" or "#70" mean this bean).

Implementation: ksk-puy1 (named in the queue section "Step rate (69-73)"; the test itself names no bean)

- [ ] **Closes:** "any number of motors at once" for the parallel slots.
- **Equipment:** logic analyser on all four STEP pins (PB13, PB10, PB0,
  PB3).
- **Do:** on #73's sweep bench image (`--set burst-limit=25`),
  `$DEVICE --serial $DEV bench stream --profile c --steps 5 --seconds 2`
  (motors 0-3 at 5 steps per tick together). Pin timing only: whether the
  tick fits is #73's sweep, not this test (it may end in `Late`).
- **Expected:** every motor gets exactly its count per tick (rising edges
  per 50 us), pulses of all motors start together in each slot; the
  stream's position check bit-exact if it ends without a fault. Counts
  that differ per motor (a motor's pulses stop after its count, the run
  bookkeeping `G0_BURST_COST.run`) are not covered by the bench profiles
  (all motors of a profile c run have the same count): record that as
  untested.

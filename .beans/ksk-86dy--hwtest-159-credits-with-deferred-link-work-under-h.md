---
# ksk-86dy
title: "hwtest 159: Credits with deferred link work under host traffic (ksk-dhie step 2)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 159 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 159" or "#159" mean this bean).

Implementation: ksk-dhie

- [ ] **Closes:** ksk-dhie step 2 (Credits serialised in thread mode,
  rebuilt from the state at send time).
- **Equipment:** as #151 (SKR Mini E3 V3.0, USB, debug probe for the
  defmt log), 12/24 V on for `driver setup`, no motor.
- **Build:** the step-2 commit, `cargo build-fw btt-skr-mini-e3-v3.0 --board`.
- **Do:** `$DEVICE --serial $DEV driver setup 0 --current 0.6`, then
  `$DEVICE --serial $DEV stream` three times, the second and third with
  `while :; do $DEVICE --serial $DEV identify; done` running in another
  shell (USB traffic delays `link_work`); then
  `$DEVICE --serial $DEV motor disable 0`.
- **Expected:** every run prints `streamed 201 segments, N checks, final
  position P (bit-exact)` with no fault (no `QueueUnderrun`) and no
  `tx_dropped` in the log; under traffic the same.
- **Notes:** in the simulator and fw-core tests a Credit is rebuilt from
  the ring fill when L sends it, and M decides "a Credit is due" against
  the free slots L last reported (`tests_schedule`). An earlier build of
  the branch sent H's stale snapshot, which could overwrite a newer
  enqueue acknowledgement; that came from the branch's own deferred
  sending and never existed on `main`. H also hands no second Credit
  while one is unsent, so a lagging `link_work` sends no more Credits
  than `main` (test `starved_link_work_sends_no_more_credits_than_firmware_order`);
  under traffic the log's Credit count per stream should not exceed
  `main`'s.

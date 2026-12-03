---
# ksk-0a8s
title: "hwtest 158: Tick cost after the core split (ksk-dhie step 2)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 158 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 158" or "#158" mean this bean).

Implementation: ksk-dhie

- [ ] **Closes:** ksk-dhie step 2 gate (tick cost within 10 % of `main`).
- **Equipment:** as #151 (SKR Mini E3 V3.0, USB, debug probe for the
  defmt log, no printer config, VM off, nothing configured).
- **Build:** the step-2 commit, both images as #151: `cargo build-fw
  btt-skr-mini-e3-v3.0 --board` and `CARGO_TARGET_DIR=target-profile cargo
  build-fw btt-skr-mini-e3-v3.0 --board --features tick-profile`.
- **Do:** as #151 (a) and (b): boot, `$DEVICE --serial $DEV identify`, idle
  60 s with the log attached, then 30 s with
  `while :; do $DEVICE --serial $DEV identify; done` running; the same with
  the profile image.
- **Expected:** idle `motion tick cost ... typical T` at most 68 (main:
  62), fast path `f` at most 36 (main: 33), `max` well below 350; every
  housekeeping slot within a few device ticks of main's (thermal 150/10,
  credits 19/19, host-watch 16/16, sensors 6/5, eddy-probe-flush 15/14, board
  15/10). With host traffic the thermal slot is no larger than idle (the
  report is serialised by the `link-work` site in thread mode, not in the
  tick); the `link-work` lock hold (one message per hold) shows that
  cost instead, at most one thermal report's serialisation. Profile image:
  `m-intake` and `h-intake` a few device ticks each. Record T, N, every
  split pair, the per-phase figures and the holds in ksk-dhie.
- **Notes:** the first step-2 build (before the tick-cost rework) measured
  idle typical 253-267, fast path 126, every H slot about +145 (proposal
  section 12 "Tick cost rework"); the expected figures come from QEMU
  instruction traces, not cycles (QEMU does not model M0+ timing).
- **Observed 2026-11-28 (branch head before the round-3 trims; SKR Mini
  G0B1, device ticks, period 400; main in brackets):** idle tick typical
  70-71 (62), max 226 (199); fast path 37/36 (35/33); thermal 175/21
  (150/10) idle, max 231 with host traffic (442); tick max with host
  traffic 283-384 (491); credits 18/18 (19/19); host-watch 26/26 (16/16),
  333 at host loss (124); sensors 17/17 (6/5); eddy-probe-flush 19/19 (15/14);
  board 20/16 (15/10). Lock holds under clock/identify traffic:
  usb-handle 666-694 (590-620), the log's "other" 306-353, which was the
  `link-work` site printed under the wrong label (fixed: the line now
  prints `link-work` and `other` separately). Idle +14 %: gate not met.
  Round 3 then: `link_work` serialises one message per lock hold
  (`Device::link_work_step`), M's idle check one load fewer (QEMU: idle
  fast path -7 instructions). Re-run (b) for the new figures.
- **Observed 2026-11-28 (branch tip `qqrvxwps`, tick-cost rework; SKR
  Mini G0B1, idle, device ticks, period 400; main in brackets): GATE
  PASSED.** Tick typical/max, host silent 52/204 (62/199); fast path
  max/typical 26-27/24-25 (35/33); thermal 164/13-16 (150/10); credits
  12/11 (19/19); host-watch 18/17, 346 at host loss (16/16, 124);
  sensors 10/9 (6/5); eddy-probe-flush 14/14 (15/14); board 16/11 (15/10);
  tick max with host traffic (clock, identify) 262-385 (491); lock holds
  with traffic usb-handle 656-684 (590-620), link-work 343-346; max entry
  lateness with traffic 1488-3033 (1544-4728). The review fix round
  after it leaves the idle paths of M and of the H slots unchanged; the
  coordinator re-measures before landing (gate: typical <= 71, fast path
  typical <= 36).

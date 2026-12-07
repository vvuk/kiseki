---
# ksk-510v
title: 'hwtest 155: Interrupt priorities: read-back line, lateness idle and under USB traffic (ksk-dhie step 1)'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T03:03:05Z
parent: ksk-e56h
---

Hardware test 155 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 155" or "#155" mean this bean).

Implementation: ksk-dhie

- [ ] **Closes:** ksk-dhie step 1 gate (`docs/firmware-contexts-proposal.md`
  section 10).
- **Equipment:** SKR Mini E3 V3.0, USB to the host; debug probe attached
  for the defmt log. No printer config, VM off, nothing configured.
- **Build:** the default image (`cargo build-fw btt-skr-mini-e3-v3.0 --board`).
- **Do:** (a) `cd fw && cargo run --release`; read the boot log. (b)
  `$DEVICE --serial $DEV identify`, then idle 60 s with the log attached.
  (c) 30 s with `while :; do $DEVICE --serial $DEV identify; done` running.
- **Expected:** (a) two lines `interrupt priorities read back (boot,
  levels of 4): SysTick 0, NVIC lines 0..31 min 2 max 2 (0 not at 2;
  first None)` and, about 2 s later, the same with `after start`; no
  `InterruptPriority` error, LED normal. (b) and (c): every 10 s line
  `max entry lateness L device ticks (site S), ...; lock hold max: ...`
  has L at most the longest critical section in that window: the largest
  of the `lock hold max` figures (usb-handle dominates under (c)), plus a
  few device ticks of entry latency; L is no longer above the holds
  because of a HAL handler body (USB, TIM3). Under (c) L stays below 400
  (one motion tick). Record L, S and the holds against #151/#153 in
  ksk-dhie; L should not exceed the `usb-handle` hold by more than about
  20 device ticks.
- **Notes:** a mismatch (anything not at 2, or SysTick not at 0) latches
  `InterruptPriority` with the link up (LED four flashes then 1 s dark);
  record the line and the fault's detail (`$DEVICE --serial $DEV identify`
  shows it). The H723 has the same line with `0..163`
  and `levels of 16` (not on hand: run with the Octopus when it is).
- **Observed** (2026-11-28, first ctx1 commit, before the fix round: boot
  check only, refusal on a mismatch; SKR Mini, default image): boot log
  `SysTick 0, NVIC lines 0..31 min 2 max 2 (0 not at 2)`; USB up after
  0.56 s; idle max entry lateness 43-45 device ticks (unchanged from
  #153), tick typical 62, max 199. Under host traffic (clock sync,
  identify) max entry lateness 1544-4728 device ticks at site
  `usb-handle`, with usb-handle lock holds of about 590-620, and a
  thermal slot of 442 device ticks whenever a host is connected: both
  pre-existing, not caused by this change, for steps 2-3 of the proposal.
  Still owed: (a) on the fix-round image (the `after start` line) and an
  L under (c) that matches the holds.


## Observation 2026-12-05 (hwtest 268)
On the EBB36 CAN image the priority check fails: InterruptPriority detail 22 = NVIC line 21 (G0B1 TIM16/FDCAN1_IT0), SysTick correct, latched at the after-start re-check (tick 8,038,080 = 1.005 s). Bug ksk-azro.

---
# ksk-ex52
title: "hwtest 151: Split tick: idle and per-item cost, entry lateness by site (ksk-2v2n)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 151 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 151" or "#151" mean this bean).

Implementation: ksk-2v2n

- [ ] **Closes:** ksk-2v2n (idle target, lateness cause).
- **Equipment:** USB to the host; debug probe attached for the defmt log
  (`probe-rs run`). **No printer config, motor power (VM) off**, nothing
  configured.
- **Build:** both, opt-level 2: the default image
  (`cargo build-fw btt-skr-mini-e3-v3.0 --board`) and the profile image
  (`CARGO_TARGET_DIR=target-profile cargo build-fw btt-skr-mini-e3-v3.0 --board --features tick-profile`,
  ELF under `fw/target-profile/thumbv6m-none-eabi/release/`).
- **Do:** (a) default image: boot, `$DEVICE --serial $DEV identify`, leave it
  idle 60 s with the log attached; then 30 s with
  `while :; do $DEVICE --serial $DEV identify; done` running. (b) the same
  with the profile image.
- **Expected:** every 10 s three lines. `motion tick cost max N typical T`:
  idle T at most about 60 (15 % of 400; before ksk-2v2n 183) and N well
  below 350. `tick split max/typical: fast F/f, thermal ..., credits ...,
  host-watch ..., sensors ..., eddy-probe-flush ..., board ...`: record every
  pair; the thermal max (a report tick) is the worst housekeeping item.
  `max entry lateness L device ticks (site S), ...; lock hold max: ...`:
  record L, S and every hold. With defmt-rtt no longer blocking
  (`disable-blocking-mode`), L should stay below about one motion tick (400 device ticks = 50 us at 20 kHz; 800 on a G0 burst image at 10 kHz);
  if it is still in the milliseconds, S names the thread-mode site that
  was marked at that entry (`unmarked` = executor, an interrupt handler,
  an unmarked log line or embassy internals) and the per-site holds show
  whether the device lock was it. Record in ksk-2v2n. (b) the profile's
  per-phase figures, fast path (`pins`..`reports`) under about 30.
- **Notes:** the image never blocks on RTT (`disable-blocking-mode`), so
  under load a defmt line may be dropped; that is expected and no safety
  path depends on a log line (trips and faults reach the host over the
  protocol and the LED). L and the `log` site are meaningful only with the
  probe attached (the blocking-mode cause is what is being tested). The
  site is the one marked at SysTick entry, a hint and not proof of the
  cause. Lock holds are measured inside the critical section since the
  ksk-2v2n fix round; before it they included the motion tick that ran
  as the lock was released.
- **Observed** (2026-11-28, branch ticksplit before the fix round, SKR
  Mini, G0B1, default image, nothing configured): tick typical 76, max
  197 of 400; fast path typical 32; thermal slot typical 65, max 149;
  credits 20; host-watch 15 (125 max once, at host loss); sensors 8;
  eddy-probe-flush 16; board 13. Max entry lateness 1989 at site `log`. Lock
  holds up to: usb-handle 211, driver-bus 217, probe 192, supervisor 167
  (each the motion tick's own maximum plus the actual hold: measured
  outside the critical section then). Fix round: the thermal slot idles
  with every output off (expected about the board slot's 13 typical) and
  holds are measured inside the lock; re-run (a) on the fix-round image
  and record again. Still open: the `log` lateness (about 250 us).

---
# ksk-fhfg
title: "hwtest 044: Watchdog resets a hung executor; reset cause reported"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 44 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 44" or "#44" mean this bean).

Implementation: ksk-898b

- [ ] **Closes:** ksk-898b ("induced hang").
- **Equipment:** logic analyser on X ENABLE PB14 and the status LED (PD8)
  optional; no probe attached (a halted core freezes the IWDG, see 22).
- **Do:** `cargo build-fw btt-skr-mini-e3-v3.0 --board --features watchdog-test`, flash
  it, open a session (`$DEVICE --serial $DEV identify`) and within 10 s of boot
  `$DEVICE --serial $DEV host-timeout off; $DEVICE --serial $DEV motor enable 0`
  (needs `driver setup 0` first, VM on; skip the enable without VM).
- **Expected:** 10 s after boot the image spins in thread mode with SysTick
  still running (log "watchdog-test: hanging the executor"); about 0.5 s
  later (0.45..0.6 s with LSI tolerance) the chip resets: USB re-enumerates,
  the LED restarts the slow blink, PB14 goes inactive at the reset (hi-Z,
  then driven inactive at init). The next `identify` prints
  `reset_cause: { independent_watchdog: true, pin: true, ... }` and the
  WARNING line; the one after a normal reset does not (flags cleared).
  It repeats every ~10.5 s (expected for this test image). Reflash a
  normal image afterwards and check `identify` shows `watchdog: true` and
  no watchdog flag after a plain power cycle (`power: true`).

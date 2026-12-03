---
# ksk-zan2
title: "hwtest 168: A refused motion tick latches InternalError (ksk-q35o)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 168 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 168" or "#168" mean this bean).

Implementation: ksk-q35o

- [ ] **Closes:** ksk-q35o on hardware (the refused-tick latch,
  `docs/firmware-contexts-proposal.md` section 13 "second user").
- **Equipment:** SKR Mini E3 V3.0 over USB; debug probe for the log
  (optional); meter on a driver EN. **No printer config, motor power (VM)
  off.**
- **Build:** `cargo build-fw btt-skr-mini-e3-v3.0 --board --features refused-tick-test`;
  flash as in #17.
- **Do:** before 5 s after boot: `$DEVICE --serial $DEV motor enable 0`
  (succeeds, EN active). Wait 10 s. Then `$DEVICE --serial $DEV identify`;
  `$DEVICE --serial $DEV motor enable 0`; `$DEVICE --serial $DEV clear-fault`;
  `$DEVICE --serial $DEV identify`; `$DEVICE --serial $DEV bootloader`; flash the
  default image back.
- **Expected:** about 5 s after boot the log shows `refused-tick-test:
  thread mode holds the motion state for three ticks`, then `motion tick
  refused its state (N refusals, a second user): InternalError latched
  ...` with N 2 or 3, and the 10 s log line `motion interrupt state
  refused N accesses`. EN goes inactive at that moment and stays so. LED:
  fast blink (latched fault). The first `identify` prints `fault reported:
  Fault { source: System, code: InternalError, severity: Shutdown, ... }`
  with detail 0x0001_0000 + N (65538 or 65539); `motor enable 0` fails naming `Faulted`;
  `clear-fault` clears nothing and the fault is shown again; the second
  `identify` answers; `bootloader` is accepted. No watchdog reset (the
  interrupt kept counting while refused).

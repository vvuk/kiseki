---
# ksk-k6nz
title: "hwtest 041: USB unplugged mid-move: motion stops at once, release after the timeout"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
blocked_by:
    - ksk-1n0n
---

Hardware test 41 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 41" or "#41" mean this bean).

Implementation: blt-pqc3

- [ ] **Closes:** blt-pqc3 (hardware check: disconnect stops motion).
- **Needs:** test 40; carriage in the middle of X.
- **Do:** `$DEVICE --serial $DEV move 0 32000 20` (10 turns in 20 s; reduce
  if the axis is short) and pull the USB cable after about 2 s. Repeat
  with Ctrl-C of the CLI instead of unplugging (the port closes, DTR
  drops). Repeat once more and plug the cable back in within 2 s, then run
  `$DEVICE --serial $DEV clear-fault` at once.
- **Expected:** the carriage stops within one motion tick of the unplug
  (no visible coast; on the logic analyser STEP stops within 1 ms of the
  USB disconnect) and keeps holding; about 5 s after the last host message
  it releases. With Ctrl-C: the same (DTR drop is a session change).
  With the quick replug: it stops, still holds after reconnecting, and
  `clear-fault` reports `HostLost` with severity `StopMotion`, detail 0;
  the motor stays energised as long as a host keeps talking. Note: a board
  powered from USB alone resets on unplug; the TMC2209s then have no logic
  supply anyway; this test needs the 12/24 V supply powering the board.

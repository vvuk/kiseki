---
# ksk-kr7x
title: "hwtest 043: Ctrl-C (SIGINT) and SIGTERM mid-move"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
blocked_by:
    - ksk-hbzd
    - ksk-ieln
    - ksk-u7ed
    - ksk-hs6h
---

Hardware test 43 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 43" or "#43" mean this bean).

Implementation: blt-qxvy

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** blt-qxvy review item 8 (exit paths).
- **Needs:** tests 36-39. Head mid-travel, homed.
- **Do:**

  ```sh
  kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl exec M17 G28 'G1 X200 F1200'
  # (a one-shot) press Ctrl-C about 2 s into the X move; then: echo $?
  ```

  Repeat with `kill -TERM <pid>` from a second terminal, then with
  `kill -KILL <pid>`. Then press Ctrl-C during a homing approach
  (`kiseki-printer --config ... exec M17 'G28 Z'`, about 2 s in; the Z
  approach can take ~50 s), and once during bring-up (right after
  starting the command). A first SIGINT/SIGTERM of a one-shot `exec`
  clears the queue and aborts the running line, then ends through the
  daemon's shutdown (every device halted, heaters off, motors released),
  exit 130; a second signal is the emergency stop, exit 131.
- **Expected:** SIGINT and SIGTERM: the X motor stops within about 20 ms
  of the signal (logic analyser on X STEP, or by eye: no further travel),
  the one-shot reports the aborted line and ends through its shutdown (the
  old CLI's `signal: halting every device and releasing the motors` line
  is gone), every motor goes slack right after (driver ENABLE inactive), exit code
  130. During the Z homing approach: Z stops at once (not at the end of
  the approach), the one-shot exits within about 0.5 s with code 130, Z is not
  homed. During bring-up: bring-up finishes, the machine shuts down, exit
  130, nothing stays energised. SIGKILL (USB): the kernel closes the port,
  DTR drops and the firmware stops the move at once (the head does not
  reach X200) and keeps the motors energised; after the host-loss timeout
  (5 s default) every motor goes slack, and the next bring-up warns that
  the latched `HostLost` fault (`StopMotion`, detail 0) was cleared. (On
  CAN the queued move would instead run to its end before the release.)

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.

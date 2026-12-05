---
# ksk-7uu9
title: 'hwtest 263: Lowering the host-loss timeout after a quiet spell does not trip it at once'
status: todo
type: task
created_at: 2026-12-05T20:58:50Z
updated_at: 2026-12-05T20:58:50Z
parent: ksk-0juz
---

Implementation: ksk-tpbz (audit finding 6: `house.rs::set_host_timeout` zeroes the accumulated silence).

- [ ] **Closes:** ksk-tpbz, finding 6 on hardware.
- **Equipment:** SKR Mini E3 V3.0 on USB; the analyser on the X driver enable pin, or watch the motor hold by hand.
- **Setup:** Common setup (`docs/hardware-test-queue.md`); hwtest 042 done first.
- **Do:**

  ```sh
  for i in $(seq 1 50); do
    $DEVICE --serial $DEV clear-fault        # the previous round's HostLost
    $DEVICE --serial $DEV host-timeout 5
    $DEVICE --serial $DEV motor enable 0
    sleep 3                                  # quiet: over 1 s, under 5 s
    $DEVICE --serial $DEV host-timeout 1     # lower it
    sleep 2                                  # over 1 s: the watch expires
  done
  $DEVICE --serial $DEV clear-fault
  $DEVICE --serial $DEV host-timeout 5      # back to the default
  ```

  Each round ends with the motor enabled and the host silent past the new
  1 s timeout, so the device latches a `HostLost` fault (severity
  `Shutdown`: every driver released; `house.rs::run_host_watch`, busy
  because the motor is enabled). A latched fault refuses the next enable
  (`EnableError::Faulted`), hence the `clear-fault` that starts every
  round. The drivers stay configured through a `Shutdown` and its clear
  (`docs/protocol.md`, "Host liveness"), so no `driver setup` is needed.
  Capture the enable pin across the run and keep the console output.
- **Expected:**
  - Every round's `clear-fault` (from round 2 on, and the final one)
    prints `cleared` with a `HostLost` fault whose `detail` is `1000` (the
    1 s timeout); the first round's prints `no fault was latched`. Every
    `motor enable 0` is accepted.
  - On the enable pin, every round the motor releases about 1 s (1.0 to
    1.1 s) after the `host-timeout 1` write: the fault comes from the new
    timeout counted from that write, never at the moment of the write.
    A release within about 100 ms of the write fails the test. This
    timing is the only pass/fail criterion: the fault's `detail` is the
    timeout in force when it trips, so `1000` only confirms that the
    lowered timeout tripped and reads the same for a trip at the write.
  - No reset, no other fault.

  The faulting interleaving (the motion interrupt preempting right after
  the write is forwarded) cannot be forced on the board; the simulator
  test `tests_ctx_schedule::lowering_the_timeout_does_not_trip_an_already_long_silence`
  forces it. This test checks the change costs nothing on the board and
  the lowered timeout still trips on real silence.

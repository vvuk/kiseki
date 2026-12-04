---
# ksk-1n0n
title: "hwtest 040: Host process killed with motors enabled: release after the timeout"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
blocked_by:
    - ksk-ful0
    - ksk-qpw4
---

Hardware test 40 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 40" or "#40" mean this bean).

Implementation: blt-pqc3

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** blt-pqc3 (hardware check: release on host loss).
- **Needs:** test 31 (X motor configured and moving), 12/24 V on, stopwatch
  or phone video; defmt log optional.
- **Do:**

  ```sh
  $DEVICE --serial $DEV host-timeout          # expect 5 s (boot default)
  $DEVICE --serial $DEV driver setup 0 --current 0.6
  $DEVICE --serial $DEV motor enable 0        # prints the 5 s release note
  ```

  Start the stopwatch when the command returns; push the carriage by hand
  every second. Then with a daemon session: start `kiseki-printer
  --config configs/printers/ender3-skr-mini-test-fixture.kdl`, from a second terminal
  `kiseki-cli enable` and `kiseki-cli home x`, wait 30 s, and `kill -9`
  the `kiseki-printer` process during that wait.
- **Expected:** the carriage holds torque for about 5 s after the CLI
  exits, then can be pushed (release at 5 s +- 0.1 s; record the time).
  During the 30 s wait nothing releases (the clock service keeps the
  device fed); after `kill -9` the motors release about 5 s later. On
  reconnect `$DEVICE --serial $DEV clear-fault` reports `HostLost` (severity
  `Shutdown`, detail 5000), and `motor enable 0` works without a new
  `driver setup` (the configured flag survives). Repeat the `kill -9`
  and reconnect with a daemon instead (start `kiseki-printer --config
  configs/printers/ender3-skr-mini-test-fixture.kdl` again; `kiseki-cli log`): bring-up
  logs the warning that device `main` held fault HostLost (System, Shutdown,
  detail 5000) from a previous session, cleared, and continues (idle, not
  latched); `kiseki-cli enable` then works.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.

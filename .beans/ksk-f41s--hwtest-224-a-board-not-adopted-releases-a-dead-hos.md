---
# ksk-f41s
title: "hwtest 224: A board not adopted releases a dead host's drivers (ksk-qung) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-esyi
---

Hardware test 224 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 224" or "#224" mean this bean).

Implementation: ksk-qung

- **Energised:** every driver of the SKR (X, Y, Z and E: the `machine`
  session's `enable` enables them all; it cannot enable one alone), holding,
  never moved, with the motor supply on; no heater. Needs the user present
  because drivers are enabled. **Z drops** when its driver releases (belted
  Z, see "Z session rule" above), which this test makes happen on purpose:
  before `enable`, rest the carriage on the bed or on a block (nothing
  between nozzle and bed that it can hit), and keep it resting there for
  the whole test. The part without a driver (identify only) cannot show the
  release, so there is none.

- [ ] **Closes:** (a) identify and describe do not restart the device's
  host-loss timer (`docs/protocol.md` "Host-loss watchdog"): a host that
  only identifies the board (a bring-up refusing it in pass 1 and retrying,
  an identify poll) does not keep a dead host's drivers enabled; (b) a
  bring-up that fails after pass 1 releases the boards it started at once.
  Run on the simulator only so far (`crates/kiseki-host/tests/refused_board.rs`:
  released 5.0 s after the last session message, heater off at 2 s;
  `crates/kiseki-machine/tests/failed_bringup.rs`: released by the end of
  the first failed attempt).
- **Equipment:** the SKR on USB with the image of this change
  (`cargo build-fw configs/printers/ender3-hwtest.kdl --device main`),
  `configs/printers/ender3-hwtest.kdl`, and two copies of it, never
  committed: `/tmp/wrong-id.kdl` with `id=` on the device's link changed to
  another valid id (refused with `IdMismatch` after identify only), and
  `/tmp/too-fast.kdl` with the kinematics `max-velocity` raised from 50 to
  5000 mm/s (loads as a config: `kiseki-cli --config /tmp/too-fast.kdl --board-dir configs/boards
  config` prints it; the SKR's 80 usteps/mm at 5000 mm/s is 400 k steps/s,
  above the image's step limit of about 120 k, so the bring-up is refused
  with `StepRate`, a check made after pass 2 has started the board: clock
  exchange, fault clear, endstop input set-up and position reads).
  The copies live outside `configs/`, so every command on them carries
  `--board-dir configs/boards`. Check that the config loads before the run; an unknown input name or a
  bad pin is a config error that sends nothing and would not test (b).
- **Do** (carriage resting on the bed or a block throughout):

  ```sh
  # (a) refused in pass 1
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine
  #   > enable       (X, Y, Z and E hold)
  # from another terminal: kill -KILL the kiseki-cli process (no shutdown)
  for i in $(seq 30); do kiseki-cli --config /tmp/wrong-id.kdl --board-dir configs/boards machine status; sleep 2; done
  # (a second variant: `while true; do kiseki-device identify; sleep 0.2; done`)
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine status
  # (b) refused after pass 1 (start the second command at once after the kill)
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine
  #   > enable
  # from another terminal: kill -KILL the kiseki-cli process
  # (note the time of the kill: the shaft holds)
  kiseki-cli --config /tmp/too-fast.kdl --board-dir configs/boards machine status
  ```

- **Pass:** (a) every refusing run prints the `IdMismatch` error; the X
  shaft turns freely (and Z settles onto its support) about 5 s after the
  kill although the refusals continue (by hand, or the TMC's enable LED
  where visible); the last command connects and reports `HostLost` held
  from a previous session, cleared (not a lock-out). (b) the run prints the
  `StepRate` error within about 1 s of the kill, and the drivers release
  as it exits: the X shaft turns freely (and Z settles) within 1 s of the
  error, at most about 3 s after the kill, that is before the 5 s timeout
  that would release them anyway. Fail: holding torque still there 3.5 s
  after the kill in (b) (only the timeout, at 5 s, then frees it), or 10 s
  after the kill in (a).
- **Output to keep:** time of the kill, of the error print and of the release (stopwatch), the
  outputs of the refusing runs and of the last command.

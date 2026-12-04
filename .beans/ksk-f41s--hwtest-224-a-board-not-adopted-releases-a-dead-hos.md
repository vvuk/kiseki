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

- **Energised:** every driver of the SKR (X, Y, Z and E: `kiseki-cli
  enable` enables them all; it cannot enable one alone), holding,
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
  Rewritten for the daemon (ksk-s4w3), checked against the code: the dead
  host is now a `kiseki-printer` daemon killed with `kill -KILL` after
  `kiseki-cli enable` (its session's lifeline, `kiseki/host/alive` from the
  machine's service thread, dies with the process, exactly as the killed
  `machine` session's did; its device lock goes with it, so the next
  program can open the board). The refusing and failing bring-ups are
  one-shot `kiseki-printer ... exec M114` runs: each brings the config up
  once through the same `Machine::start_with` as the standalone path
  (pass 1 identify and describe as a session, `kiseki-machine`
  `machine.rs`; on an error the daemon closes the links and reports
  `bring-up failed: ...`, `kiseki-printer` `core.rs` `bring_up`), then
  exits 3. So (a) and (b) close the same claims as before.
- **Equipment:** the SKR on USB with the image of this change
  (`cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main`),
  `configs/printers/ender3-skr-mini-eddy.kdl`, and two copies of it, never
  committed: `/tmp/wrong-id.kdl` with `id=` on the device's link changed to
  another valid id (refused with `IdMismatch` after identify only), and
  `/tmp/too-fast.kdl` with the kinematics `max-velocity` raised from 50 to
  5000 mm/s (loads as a config: `kiseki-printer --config /tmp/too-fast.kdl --board-dir configs/boards
  check` prints it; the SKR's 80 usteps/mm at 5000 mm/s is 400 k steps/s,
  above the image's step limit of about 120 k, so the bring-up is refused
  with `StepRate`, a check made after pass 2 has started the board: clock
  exchange, fault clear, endstop input set-up and position reads).
  The copies live outside `configs/`, so every command on them carries
  `--board-dir configs/boards`. Check that the config loads before the run; an unknown input name or a
  bad pin is a config error that sends nothing and would not test (b).
- **Do** (carriage resting on the bed or a block throughout):

  ```sh
  # (a) refused in pass 1
  kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl &   # terminal 1: the daemon, idle
  kiseki-cli enable                                               # X, Y, Z and E hold
  kill -KILL <pid of the daemon>                                  # a dead host: no shutdown
  for i in $(seq 30); do kiseki-printer --config /tmp/wrong-id.kdl --board-dir configs/boards exec M114; sleep 2; done
  #   each run a one-shot: one bring-up, refused, exit 3
  # (a second variant: `while true; do kiseki-device identify; sleep 0.2; done`)
  kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl &   # the daemon again
  kiseki-cli status; kiseki-cli log                               # idle; the HostLost warning
  kill -TERM <pid of the daemon>
  # (b) refused after pass 1 (start the one-shot at once after the kill)
  kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl &
  kiseki-cli enable
  kill -KILL <pid of the daemon>
  # (note the time of the kill: the shaft holds)
  kiseki-printer --config /tmp/too-fast.kdl --board-dir configs/boards exec M114
  ```

- **Pass:** (a) every refusing run prints `bring-up failed:` with the `IdMismatch` error; the X
  shaft turns freely (and Z settles onto its support) about 5 s after the
  kill although the refusals continue (by hand, or the TMC's enable LED
  where visible); the daemon started last connects (`idle`) and reports
  `HostLost` held from a previous session, cleared (a warning in its log,
  not a lock-out: the daemon does not latch on `HostLost`). (b) the run
  prints `bring-up failed:` with the `StepRate` error within about 1 s of
  the kill, and the drivers release as it exits (exit 3): the X shaft
  turns freely (and Z settles) within 1 s of the
  error, at most about 3 s after the kill, that is before the 5 s timeout
  that would release them anyway. Fail: holding torque still there 3.5 s
  after the kill in (b) (only the timeout, at 5 s, then frees it), or 10 s
  after the kill in (a).
- **Output to keep:** time of the kill, of the error print and of the release (stopwatch), the
  outputs of the refusing runs and of the last command.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
